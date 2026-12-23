package io.github.sokolcloud.rustket.ui

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.app.AccountEntry
import io.github.sokolcloud.rustket.app.AppCore
import io.github.sokolcloud.rustket.app.CardLine
import io.github.sokolcloud.rustket.app.CardRules
import io.github.sokolcloud.rustket.app.KindIcon
import io.github.sokolcloud.rustket.app.LargeFont
import io.github.sokolcloud.rustket.app.MembersModel
import io.github.sokolcloud.rustket.app.MembersRules
import io.github.sokolcloud.rustket.app.MessageSearchRules
import io.github.sokolcloud.rustket.app.OpenRoom
import io.github.sokolcloud.rustket.app.PanelKey
import io.github.sokolcloud.rustket.app.PanelKind
import io.github.sokolcloud.rustket.app.RoleChip
import io.github.sokolcloud.rustket.app.RoleRules
import io.github.sokolcloud.rustket.app.RowRules
import io.github.sokolcloud.rustket.app.Screen
import io.github.sokolcloud.rustket.app.SpokenRules
import io.github.sokolcloud.rustket.app.TextLimits
import io.github.sokolcloud.rustket.app.RoomDetailsModel
import io.github.sokolcloud.rustket.app.UserCardModel
import io.github.sokolcloud.rustket.app.text
import io.github.sokolcloud.rustket.ffi.MemberRow
import io.github.sokolcloud.rustket.ffi.UserCard
import kotlinx.coroutines.delay

/**
 * The partner of a one-to-one direct message on its details screen, in place of the room's texts
 * ([username]: `RoomDetails.dm_username`): their card, read by user name with the room.
 */
@Composable
fun PartnerCard(core: AppCore, entry: AccountEntry, room: OpenRoom, username: String) {
    val model = remember(core, room, username) { core.partnerCard(room, username) } ?: return
    CardBody(core, entry.serverId, model)
}

/**
 * The user's card open over the screen on display ([AppCore.card]): a bottom sheet without a half
 * state (the first Back closes it, also after a drag up to the member's actions); it scrolls.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun UserCardHost(core: AppCore) {
    val model by core.card.collectAsStateWithLifecycle()
    val m = model ?: return
    val sheet = rememberSheetState(skipPartiallyExpanded = true)
    ModalBottomSheet(onDismissRequest = { core.closeCard() }, modifier = Modifier.sheetTitle(str(R.string.room_panel_user_info)), sheetState = sheet) {
        Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).sheetSides().padding(bottom = 16.dp)) {
            Text(
                str(R.string.room_panel_user_info),
                style = MaterialTheme.typography.titleMedium,
                modifier = Modifier.padding(horizontal = 16.dp).semantics { heading() },
            )
            CardBody(core, m.serverId, m)
        }
    }
}

/**
 * A card's content: progress, the failure with Retry, or the person; how the last member action
 * ended right above the member's actions (above the rest when the person is not shown).
 */
@Composable
private fun CardBody(core: AppCore, serverId: String, model: UserCardModel) {
    val state by model.state.collectAsStateWithLifecycle()
    val card = state.card
    val failure = state.failure
    // Said in the card: a notice would be drawn under the sheet.
    if (card == null) state.said?.let { CardSaid(it) }
    when {
        card != null -> Person(core, serverId, model, card, state.said)
        failure != null -> Column(horizontalAlignment = Alignment.CenterHorizontally, modifier = Modifier.fillMaxWidth().padding(16.dp)) {
            Text(
                tr(failure.text),
                style = MaterialTheme.typography.bodyLarge,
                color = if (failure.retry) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant,
                textAlign = TextAlign.Center,
                modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
            )
            if (failure.retry) TextButton(onClick = model::retry, enabled = state.canRetry) { Text(str(R.string.login_retry)) }
        }
        else -> LoadingBar(Modifier.fillMaxWidth().padding(16.dp))
    }
}

/** The avatar with presence, the name, `@username`, the status, the roles, the local time, the bio and "Message". */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun Person(core: AppCore, serverId: String, model: UserCardModel, card: UserCard, said: CardLine?) {
    val quiet = MaterialTheme.colorScheme.onSurfaceVariant
    val presence = tr(RowRules.presenceText(card.status))
    Column(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.semantics(mergeDescendants = true) {}) {
            // The status line below says the presence.
            Avatar(serverId, card.avatarUrl, card.name, KindIcon.DIRECT, 64.dp, core.clock, presence = card.status, presenceLabel = null)
            Spacer(Modifier.width(16.dp))
            Column(Modifier.weight(1f)) {
                Text(card.name.ifEmpty { card.username }, style = MaterialTheme.typography.titleLarge, maxLines = 2, overflow = TextOverflow.Ellipsis)
                if (card.username.isNotEmpty()) {
                    Text("@${card.username}", style = MaterialTheme.typography.bodyMedium, color = quiet, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
                val status = listOfNotNull(presence, card.statusText).joinToString(" · ")
                Text(status, style = MaterialTheme.typography.bodyMedium, color = quiet, maxLines = 2, overflow = TextOverflow.Ellipsis)
            }
        }
        val roles = CardRules.roles(card)
        if (roles.isNotEmpty()) {
            FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                roles.forEach { RoleTag(it) }
            }
        }
        card.utcOffsetMin?.let { LocalTime(it) }
        card.bio?.takeIf { it.isNotBlank() }?.let { bio ->
            Text(str(R.string.room_panel_bio), style = MaterialTheme.typography.titleSmall, modifier = Modifier.semantics { heading() })
            Selectable { Text(bio, style = MaterialTheme.typography.bodyMedium) }
        }
        if (CardRules.action(card) != null) {
            Button(onClick = { core.messageFrom(model) }, modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp)) {
                Icon(AppIcons.Send, contentDescription = null)
                Spacer(Modifier.width(8.dp))
                Text(str(R.string.mobile_card_message))
            }
        }
    }
    // Where the tapped row is: a sheet that scrolls (landscape, a large font) keeps it in view.
    said?.let { CardSaid(it) }
    MemberActionRows(core, model, card)
}

/** "Local time 14:05", moved on at each minute while it is shown (the wait ends with the card). */
@Composable
private fun LocalTime(offsetMin: Int) {
    var now by remember { mutableLongStateOf(System.currentTimeMillis()) }
    LaunchedEffect(offsetMin) {
        while (true) {
            now = System.currentTimeMillis()
            delay(CardRules.untilNextMinute(now))
        }
    }
    val time = CardRules.localTime(now, offsetMin, LocalIs24.current, LocalConfiguration.current.locales[0]) ?: return
    Text(tr(text("mobile.card.local_time", "time" to time)), style = MaterialTheme.typography.bodyMedium)
}

/** A role's small chip: the app's label, else the role's id (a custom role). */
@Composable
private fun RoleTag(role: RoleChip) {
    Surface(shape = RoundedCornerShape(6.dp), color = MaterialTheme.colorScheme.secondaryContainer) {
        Text(
            role.label?.let { tr(it) } ?: role.id,
            style = MaterialTheme.typography.labelSmall,
            color = MaterialTheme.colorScheme.onSecondaryContainer,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp),
        )
    }
}

/** What stands above the members in their list, in this order; the keys of these items (a row's is a string). */
private enum class MembersHead { SEARCH, ONLINE, ADMIN }

private val MEMBERS_HEAD = MembersHead.entries.size

/**
 * The members of the room over its details ([PanelKind.MEMBERS]): one list that scrolls (so that a
 * large font or a landscape screen shows rows): the search field (asked after a pause), "Online
 * only", the entries of [MembersAdminRows] while the field is empty, the rows paged at the end; a pull asks the list again (it is a snapshot
 * of the moment); a tap opens the member's card.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun MembersScreen(core: AppCore, entry: AccountEntry, screen: Screen.Panel, padding: PaddingValues) {
    val models by core.panels.collectAsStateWithLifecycle()
    @Suppress("UNCHECKED_CAST")
    val m = models[PanelKey(screen.room, PanelKind.MEMBERS)] as? MembersModel ?: return
    val state by m.state.collectAsStateWithLifecycle()
    val listState = remember(m) { LazyListState(m.position.first, m.position.second) }
    DisposableEffect(m, listState) { onDispose { m.position = listState.firstVisibleItemIndex to listState.firstVisibleItemScrollOffset } }
    LaunchedEffect(m, state.query, state.loaded) {
        if (state.loaded && m.topShown != state.query) {
            listState.scrollToItem(0)
            m.topShown = state.query
        }
    }
    PagingEffect(m, listState, MEMBERS_HEAD)
    OutcomeSay(m, SpokenRules.outcome(state, MembersRules.nothing(state)))
    val details = (models[PanelKey(screen.room, PanelKind.DETAILS)] as? RoomDetailsModel)?.state?.collectAsStateWithLifecycle()?.value?.details
    Column(Modifier.fillMaxSize().padding(padding).consumeWindowInsets(padding).imePadding()) {
        PullToRefreshBox(
            // The list's own line shows the loading ([PagedEnd]): one indicator, not two.
            isRefreshing = false,
            onRefresh = m::refresh,
            modifier = Modifier.weight(1f),
        ) {
            BoundedRows(Widths.List) { side ->
                LazyColumn(state = listState, contentPadding = PaddingValues(horizontal = side), modifier = Modifier.fillMaxSize()) {
                    item(key = MembersHead.SEARCH) { MembersSearch(m) }
                    item(key = MembersHead.ONLINE) {
                        val online = MembersRules.onlineOnly(state)
                        FilterChip(
                            selected = online,
                            onClick = { m.filter(!online) },
                            label = { Text(str(R.string.mobile_members_online_only)) },
                            leadingIcon = chosenCheck(online),
                            // As the files' type chips: the chip's own size (its touch target is 48 dp by itself).
                            modifier = Modifier.padding(horizontal = 16.dp),
                        )
                    }
                    // Always an item, so that the paging's count stands. What the facade offers: adding people and the invite link.
                    item(key = MembersHead.ADMIN) {
                        if (state.text.isEmpty()) details?.let { d -> Column { MembersAdminRows(core, screen.room, d.actions) } }
                    }
                    items(state.hits, key = { it.userId }) { row -> MemberLine(core, entry.serverId, screen.room, row) }
                    item { PagedEnd(m, state, tr(MembersRules.nothing(state))) }
                }
            }
        }
    }
}

/** The members' search field: it mirrors the model's text (a rotation and its return to the screen keep it there); it is not in the saved state. */
@Composable
private fun MembersSearch(m: MembersModel) {
    var typed by remember(m) { mutableStateOf(m.state.value.text) }
    OutlinedTextField(
        value = typed,
        onValueChange = { v ->
            val cut = TextLimits.cut(v, MessageSearchRules.MAX_TEXT)
            typed = cut
            m.type(cut)
        },
        placeholder = { Text(str(R.string.room_panel_search_members), maxLines = 1) },
        singleLine = true,
        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
        keyboardActions = KeyboardActions(onSearch = { m.submit() }),
        modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 4.dp).fieldHint(typed, str(R.string.room_panel_search_members)),
    )
}

/**
 * A member: the avatar with the presence mark, the name, `@username`, the room's roles (beside
 * them, at a larger font under them); a tap opens the card.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun MemberLine(core: AppCore, serverId: String, room: OpenRoom, row: MemberRow) {
    val quiet = MaterialTheme.colorScheme.onSurfaceVariant
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier
            .fillMaxWidth()
            .semantics(mergeDescendants = true) {}
            .clickable(role = Role.Button, onClickLabel = str(R.string.room_panel_user_info)) {
                core.openCard(serverId, CardRules.ofMember(row), room.rid)
            }
            .heightIn(min = 56.dp)
            .padding(horizontal = 16.dp, vertical = 8.dp),
    ) {
        Avatar(serverId, row.avatarUrl, row.name, KindIcon.DIRECT, 40.dp, core.clock, presence = row.status, presenceLabel = tr(RowRules.presenceText(row.status)))
        Spacer(Modifier.width(12.dp))
        val roles = RoleRules.chips(row.roles)
        val under = LargeFont.wraps(LocalDensity.current.fontScale)
        Column(Modifier.weight(1f)) {
            Text(row.name.ifEmpty { row.username }, style = MaterialTheme.typography.bodyLarge, fontWeight = FontWeight.Medium, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Text("@${row.username}", style = MaterialTheme.typography.bodySmall, color = quiet, maxLines = 1, overflow = TextOverflow.Ellipsis)
            if (under && roles.isNotEmpty()) {
                Spacer(Modifier.height(4.dp))
                FlowRow(horizontalArrangement = Arrangement.spacedBy(4.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    roles.forEach { RoleTag(it) }
                }
            }
        }
        if (!under && roles.isNotEmpty()) {
            Spacer(Modifier.width(8.dp))
            FlowRow(horizontalArrangement = Arrangement.spacedBy(4.dp), verticalArrangement = Arrangement.spacedBy(4.dp), maxItemsInEachRow = 2) {
                roles.forEach { RoleTag(it) }
            }
        }
    }
}
