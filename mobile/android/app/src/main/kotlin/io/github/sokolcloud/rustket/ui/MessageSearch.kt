package io.github.sokolcloud.rustket.ui

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TextField
import androidx.compose.material3.TextFieldDefaults
import androidx.compose.material3.TopAppBar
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
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.app.AccountEntry
import io.github.sokolcloud.rustket.app.AppCore
import io.github.sokolcloud.rustket.app.KindIcon
import io.github.sokolcloud.rustket.app.MessageSearch
import io.github.sokolcloud.rustket.app.MessageSearchRules
import io.github.sokolcloud.rustket.app.OpenRoom
import io.github.sokolcloud.rustket.app.OutcomeWatch
import io.github.sokolcloud.rustket.app.PagedState
import io.github.sokolcloud.rustket.app.Pager
import io.github.sokolcloud.rustket.app.RoomScreenState
import io.github.sokolcloud.rustket.app.Screen
import io.github.sokolcloud.rustket.app.SearchBlockRules
import io.github.sokolcloud.rustket.app.SearchFooter
import io.github.sokolcloud.rustket.app.SpokenRules
import io.github.sokolcloud.rustket.app.TextLimits
import io.github.sokolcloud.rustket.app.ThreadRules
import io.github.sokolcloud.rustket.app.text
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.SearchBlock
import io.github.sokolcloud.rustket.ffi.SearchHit
import io.github.sokolcloud.rustket.ffi.UnencryptedReason
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.filterNotNull

/** The room's "Search messages" button in its top bar (also in a preview). */
@Composable
fun SearchMessagesAction(core: AppCore, screen: Screen.Room) {
    IconButton(onClick = { core.openMessageSearch(OpenRoom(screen.serverId, screen.rid)) }) {
        Icon(AppIcons.Search, contentDescription = str(R.string.room_header_search))
    }
}

/**
 * The search's top bar: Back closes it, the field (focused when the search opens empty), its
 * clear button; under it the name of the room searched, as the room's bar shows it (a heading
 * TalkBack reads with the screen, not with each key).
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun MessageSearchBar(core: AppCore, screen: Screen.Search, state: RoomScreenState?) {
    val model by core.messageSearch.collectAsStateWithLifecycle()
    val m = model?.takeIf { it.key == screen.room }
    val session by core.session.collectAsStateWithLifecycle()
    val timeline = session?.takeIf { it.key == screen.room }?.timeline?.collectAsStateWithLifecycle()?.value
    // The handle's placeholder (before the first timeline) is not the room's header (as RoomTitle).
    val header = timeline?.takeUnless { it.epoch == 0uL && it.version == 0uL && it.header.avatarUrl.isEmpty() }?.header
    val name = header?.name ?: (state as? RoomScreenState.Shown)?.row?.name
    Column {
        TopAppBar(
            navigationIcon = { BackButton { core.back(screen) } },
            title = {
                val blocked = m?.state?.collectAsStateWithLifecycle()?.value?.block != null
                when {
                    m == null -> Unit
                    blocked -> Text(str(R.string.room_header_search), maxLines = 1, overflow = TextOverflow.Ellipsis)
                    else -> MessageSearchField(m)
                }
            },
        )
        if (name != null) {
            Text(
                name,
                style = MaterialTheme.typography.labelLarge,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                // In line with the hits below: the bar's side insets, then the list's width.
                modifier = Modifier
                    .windowInsetsPadding(TopAppBarDefaults.windowInsets.only(WindowInsetsSides.Horizontal))
                    .boundedTo(Widths.List)
                    .padding(start = 16.dp, end = 16.dp, bottom = 4.dp)
                    .semantics { heading() },
            )
        }
    }
}

@Composable
private fun MessageSearchField(m: MessageSearch) {
    // The field's own state, so that typing never waits for a flow; the model gets each change.
    var value by remember(m) {
        val typed = m.state.value.text
        mutableStateOf(TextFieldValue(typed, TextRange(typed.length)))
    }
    val focus = remember { FocusRequester() }
    // The keyboard comes up when the search opens, not again after a rotation or a hit.
    LaunchedEffect(m) { if (m.takeFocus()) focus.requestFocus() }
    TextField(
        value = value,
        onValueChange = { v ->
            // The facade takes at most this much; a longer paste is cut.
            val cut = TextLimits.cut(v.text, MessageSearchRules.MAX_TEXT)
            value = if (cut == v.text) v else TextFieldValue(cut, TextRange(minOf(v.selection.end, cut.length)))
            m.type(cut)
        },
        placeholder = { Text(str(R.string.room_panel_search_placeholder), maxLines = 1, overflow = TextOverflow.Ellipsis) },
        trailingIcon = if (value.text.isEmpty()) {
            null
        } else {
            {
                IconButton(
                    onClick = {
                        value = TextFieldValue("")
                        m.type("")
                        focus.requestFocus()
                    },
                ) { Icon(AppIcons.Close, contentDescription = str(R.string.search_clear)) }
            }
        },
        singleLine = true,
        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
        keyboardActions = KeyboardActions(onSearch = { m.submit() }),
        colors = TextFieldDefaults.colors(
            focusedContainerColor = Color.Transparent,
            unfocusedContainerColor = Color.Transparent,
            focusedIndicatorColor = Color.Transparent,
            unfocusedIndicatorColor = Color.Transparent,
        ),
        modifier = Modifier.fillMaxWidth().focusRequester(focus).fieldHint(value.text, str(R.string.room_panel_search_placeholder)),
    )
}

/** The hits under the field: pages loaded at the end, the hint, nothing found or a failure in their place. */
@Composable
fun MessageSearchScreen(core: AppCore, entry: AccountEntry, screen: Screen.Search, padding: PaddingValues) {
    val model by core.messageSearch.collectAsStateWithLifecycle()
    val m = model?.takeIf { it.key == screen.room } ?: return
    val why = m.state.collectAsStateWithLifecycle().value.block
    if (why != null) {
        SearchOff(core, screen.room, why, padding)
        return
    }
    HitsList(core, entry, m, text("room_panel.no_results"), padding) { hit -> core.openSearchHit(screen.room, hit) }
}

/** Why the room is not searched ([SearchBlockRules]), in place of the search; a large font scrolls it. */
@Composable
private fun SearchOff(core: AppCore, room: OpenRoom, why: SearchBlock, padding: PaddingValues) {
    Column(
        horizontalAlignment = Alignment.CenterHorizontally,
        modifier = Modifier.fillMaxSize().padding(padding).consumeWindowInsets(padding).verticalScroll(rememberScrollState()),
    ) {
        Column(
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(8.dp),
            modifier = Modifier
                .boundedTo(Widths.List)
                .padding(24.dp)
                .semantics(mergeDescendants = true) { liveRegion = LiveRegionMode.Polite },
        ) {
            Icon(AppIcons.Locked, contentDescription = null, tint = MaterialTheme.colorScheme.onSurfaceVariant)
            Text(tr(SearchBlockRules.title(why)), style = MaterialTheme.typography.titleMedium, textAlign = TextAlign.Center)
            Text(
                tr(SearchBlockRules.sentence(why)),
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                textAlign = TextAlign.Center,
            )
        }
        SearchAgree(core, room, why, Modifier.padding(start = 24.dp, end = 24.dp, bottom = 24.dp))
    }
}

/** [SearchOff] over a list that stays, in place of its field ([files]: of file names). */
@Composable
fun SearchOffNote(core: AppCore, room: OpenRoom, why: SearchBlock, files: Boolean, modifier: Modifier = Modifier) {
    Column(modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 8.dp)) {
        Row(Modifier.fillMaxWidth().semantics(mergeDescendants = true) { liveRegion = LiveRegionMode.Polite }) {
            Icon(AppIcons.Locked, contentDescription = null, tint = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.size(20.dp))
            Text(
                tr(SearchBlockRules.sentence(why, files)),
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.weight(1f).padding(start = 8.dp),
            )
        }
        SearchAgree(core, room, why, Modifier.align(Alignment.End).padding(top = 8.dp))
    }
}

/** The yes under the sentence where nothing else asks ([SearchBlockRules.agree]); the field comes back with the header's word. */
@Composable
private fun SearchAgree(core: AppCore, room: OpenRoom, why: SearchBlock, modifier: Modifier) {
    val label = SearchBlockRules.agree(why) ?: return
    val current by core.session.collectAsStateWithLifecycle()
    val session = current?.takeIf { it.key == room } ?: return
    val takesTap = rememberQuestionArming(why, core.clock)
    val busy by session.agreeing.collectAsStateWithLifecycle()
    Button(
        onClick = { if (takesTap()) session.writeUnencrypted(UnencryptedReason.ROOM_OFF) },
        enabled = !busy,
        modifier = modifier.heightIn(min = 48.dp),
    ) { Text(tr(label)) }
}

/**
 * The hits of [m] (the room's search, or one of its message lists): pages loaded when the end is
 * reached, the hint, [nothing] or a failure in their place; a tap shows a hit where it lives ([open]).
 */
@Composable
fun HitsList(core: AppCore, entry: AccountEntry, m: MessageSearch, nothing: LocalizedText, padding: PaddingValues, open: (SearchHit) -> Unit) {
    val state by m.state.collectAsStateWithLifecycle()
    // The place is kept by the model (a rotation, the return from a hit); the list's state lives in this composition.
    val listState = remember(m) { LazyListState(m.position.first, m.position.second) }
    DisposableEffect(m, listState) {
        onDispose { m.position = listState.firstVisibleItemIndex to listState.firstVisibleItemScrollOffset }
    }
    // A new text's first page shows from its top (once: a rotation keeps the place).
    LaunchedEffect(m, state.query, state.loaded) {
        if (state.loaded && m.topShown != state.query) {
            listState.scrollToItem(0)
            m.topShown = state.query
        }
    }
    PagingEffect(m, listState)
    OutcomeSay(m, SpokenRules.outcome(state, nothing, messages = true))
    val formats = rememberRoomFormats()
    BoundedRows(
        Widths.List,
        Modifier
            .fillMaxSize()
            .padding(padding)
            .consumeWindowInsets(padding)
            .imePadding(),
    ) { side ->
        LazyColumn(state = listState, contentPadding = PaddingValues(horizontal = side), modifier = Modifier.fillMaxSize()) {
            items(state.hits, key = { it.messageId }) { hit ->
                HitRow(entry.serverId, hit, formats, core.clock) { open(hit) }
            }
            // Not keyed: a list that holds only this line keeps no place on it.
            item { PagedEnd(m, state, tr(nothing)) }
        }
    }
}

/**
 * The end reached by [listState] (the rows of [m], then one end line): the next page, once per
 * reach (the model asks each offset once). Judged on a layout of the rows shown, never on one
 * from before they came. What is emitted is what to ask (the query and its next offset), so that
 * a page that added no row still leads to the next one. [before]: the items above the rows.
 */
@Composable
fun <T> PagingEffect(m: Pager<T>, listState: LazyListState, before: Int = 0) {
    // The collected state, read inside the snapshot: a change of the list's state runs it again, as a layout does.
    val state = m.state.collectAsStateWithLifecycle()
    LaunchedEffect(m, listState) {
        snapshotFlow {
            val info = listState.layoutInfo
            val s = state.value
            if (MessageSearchRules.reached(s, info.visibleItemsInfo.lastOrNull()?.index, info.totalItemsCount, before)) s.query to s.nextOffset else null
        }.filterNotNull().distinctUntilChanged().collect { m.reachedEnd() }
    }
}

/** Says [outcome] of [m]'s search ([SpokenRules.outcome]) once for each text or filter the person changed. */
@Composable
fun <T> OutcomeSay(m: Pager<T>, outcome: LocalizedText?) {
    val state by m.state.collectAsStateWithLifecycle()
    OutcomeSay(m, state.text.trim() to state.filter, state.query, outcome)
}

/** Says [outcome] of the list [of] when it is known ([OutcomeWatch]): [key] what the person typed and chose, [query] the model's count of the lists asked. */
@Composable
fun OutcomeSay(of: Any, key: Any?, query: Long, outcome: LocalizedText?) {
    OutcomeSayBy(remember(of) { OutcomeWatch(key, query) }, key, query, outcome)
}

/** [OutcomeSay] with a [watch] the caller keeps, for rows that are not always on screen. */
@Composable
fun OutcomeSayBy(watch: OutcomeWatch, key: Any?, query: Long?, outcome: LocalizedText?) {
    val say = rememberSay()
    val words = outcome?.let { tr(it) }
    LaunchedEffect(watch, key, query, words) { if (watch.next(key, query, words != null)) words?.let(say) }
}

/** The line after a paged list's rows: the hint, progress, [nothing], a failure with Retry. */
@Composable
fun <T> PagedEnd(m: Pager<T>, state: PagedState<T>, nothing: String) {
    val quiet = MaterialTheme.colorScheme.onSurfaceVariant
    when (MessageSearchRules.footer(state)) {
        SearchFooter.HINT -> QuietLine(str(R.string.room_panel_search_hint))
        SearchFooter.LOADING -> LoadingBar(Modifier.fillMaxWidth().padding(top = 8.dp))
        SearchFooter.MORE -> FindAsking()
        SearchFooter.NOTHING -> QuietLine(nothing)
        SearchFooter.FAILED -> {
            val e = state.error ?: return
            Column(
                horizontalAlignment = Alignment.CenterHorizontally,
                modifier = Modifier.fillMaxWidth().padding(16.dp),
            ) {
                Text(
                    tr(e.text),
                    style = MaterialTheme.typography.bodyLarge,
                    color = if (e.retry) MaterialTheme.colorScheme.error else quiet,
                    textAlign = TextAlign.Center,
                    modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                )
                if (e.retry) TextButton(onClick = m::retry, enabled = state.canRetry) { Text(str(R.string.login_retry)) }
            }
        }
        SearchFooter.ERROR -> {
            val e = state.error ?: return
            Row(
                verticalAlignment = Alignment.CenterVertically,
                modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp).padding(start = 16.dp, end = 8.dp),
            ) {
                Box(Modifier.weight(1f)) { ErrorLine(tr(e.text)) }
                if (e.retry) TextButton(onClick = m::retry, enabled = state.canRetry) { Text(str(R.string.login_retry)) }
            }
        }
        SearchFooter.NONE -> Spacer(Modifier.heightIn(min = 1.dp))
    }
}

@Composable
private fun QuietLine(sentence: String) {
    Text(
        sentence,
        style = MaterialTheme.typography.bodyLarge,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        textAlign = TextAlign.Center,
        modifier = Modifier.fillMaxWidth().padding(24.dp),
    )
}

/**
 * A hit: the author's avatar and name, its time (with the date on another day), its text on at
 * most three lines, and its marks (files, edited, in a thread). A tap shows the message where it
 * lives.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun HitRow(serverId: String, hit: SearchHit, formats: RoomFormats, clock: () -> Long, onOpen: () -> Unit) {
    val quiet = MaterialTheme.colorScheme.onSurfaceVariant
    val author = MessageSearchRules.author(hit.author)
    val time = ThreadRules.lastReplyTime(hit.tsMs, formats.today, formats.zone, formats.time, formats.stamp)
    val marks = listOfNotNull(MessageSearchRules.files(hit), MessageSearchRules.edited(hit), MessageSearchRules.inThread(hit)).map { tr(it) }
    Row(
        verticalAlignment = Alignment.Top,
        modifier = Modifier
            .fillMaxWidth()
            .semantics(mergeDescendants = true) {}
            .clickable(role = Role.Button, onClick = onOpen)
            .heightIn(min = 48.dp)
            .padding(horizontal = 16.dp, vertical = 8.dp),
    ) {
        Avatar(serverId, hit.author.avatarUrl, author, KindIcon.DIRECT, 36.dp, clock)
        Spacer(Modifier.width(12.dp))
        Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            WrappingLine(gap = 8.dp) { givesWay ->
                Text(
                    author,
                    style = MaterialTheme.typography.titleSmall,
                    fontWeight = FontWeight.SemiBold,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = givesWay,
                )
                Text(time, style = MaterialTheme.typography.labelSmall, color = quiet, maxLines = 1)
            }
            MessageSearchRules.body(hit)?.let {
                Text(it, style = MaterialTheme.typography.bodyMedium, maxLines = 3, overflow = TextOverflow.Ellipsis)
            }
            if (marks.isNotEmpty()) {
                FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), itemVerticalAlignment = Alignment.CenterVertically) {
                    if (hit.files > 0u) {
                        Icon(AppIcons.Attachment, contentDescription = null, tint = quiet, modifier = Modifier.size(14.dp))
                    }
                    for (mark in marks) {
                        Text(mark, style = MaterialTheme.typography.labelMedium, color = quiet, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    }
                }
            }
        }
    }
}
