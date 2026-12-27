package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.Abilities
import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.AccountSnapshot
import io.github.sokolcloud.rustket.ffi.BadgeVariant
import io.github.sokolcloud.rustket.ffi.Connection
import io.github.sokolcloud.rustket.ffi.Encryption
import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FoldedMark
import io.github.sokolcloud.rustket.ffi.Indicator
import io.github.sokolcloud.rustket.ffi.Me
import io.github.sokolcloud.rustket.ffi.PresenceStatus
import io.github.sokolcloud.rustket.ffi.PushState
import io.github.sokolcloud.rustket.ffi.PushStatus
import io.github.sokolcloud.rustket.ffi.RoomKind
import io.github.sokolcloud.rustket.ffi.RoomListPrefs
import io.github.sokolcloud.rustket.ffi.RoomListSnapshot
import io.github.sokolcloud.rustket.ffi.RoomPreview
import io.github.sokolcloud.rustket.ffi.RoomRow
import io.github.sokolcloud.rustket.ffi.RoomSection
import io.github.sokolcloud.rustket.ffi.RoomSort
import io.github.sokolcloud.rustket.ffi.SavedData
import io.github.sokolcloud.rustket.ffi.SectionKind
import io.github.sokolcloud.rustket.ffi.SyncStatus
import io.github.sokolcloud.rustket.ffi.TextLabel
import io.github.sokolcloud.rustket.ffi.TextValue
import io.github.sokolcloud.rustket.ffi.UnsentMark
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

private val NONE = Indicator(0u, null, dot = false, highlighted = false, marked = false)

fun row(
    rid: String,
    name: String = rid,
    kind: RoomKind = RoomKind.Channel,
    indicator: Indicator = NONE,
    favorite: Boolean = false,
    muted: Boolean = false,
    encrypted: Boolean = false,
    invited: Boolean = false,
    draft: Boolean = false,
    dm: PresenceStatus? = null,
    preview: RoomPreview? = null,
    roomName: String = name,
    read: Boolean = !indicator.marked,
    lastSeen: Long? = null,
    lastMessage: Long? = null,
    lastMessageOwn: Boolean = false,
) = RoomRow(
    rid, kind, name, roomName, "https://chat.example.com/avatar/room/$rid?size=128", indicator, favorite, muted,
    readOnly = false, encrypted = encrypted, invited = invited, hasDraft = draft, dmStatus = dm,
    lastActivityMs = 1_000L, preview = preview, read = read,
    lastSeenMs = lastSeen, lastMessageMs = lastMessage, lastMessageOwn = lastMessageOwn,
)

fun section(id: String, vararg rows: RoomRow, kind: SectionKind? = null, folded: FoldedMark? = null) =
    RoomSection(id, kind, TextLabel.Verbatim(id), rows.toList(), folded)

/** A list as the facade publishes it; [loaded]: computed after the account's first load. */
fun snapshot(revision: ULong, filter: String, vararg sections: RoomSection, loaded: Boolean = true, caughtUp: Boolean = false) =
    RoomListSnapshot(revision, filter, loaded, sections.toList(), caughtUp = caughtUp)

/** A row's fields to what is drawn; the folded sections' marks; the list's states. */
class RoomListTest {
    private fun look(indicator: Indicator) = RowRules.look(row("r", indicator = indicator))

    @Test
    fun aNumberShowsOnlyWithACountAndTakesItsColourFromTheVariant() {
        assertNull(look(NONE).badge)
        assertEquals(Badge(3u, BadgeTone.MENTION), look(NONE.copy(count = 3u, variant = BadgeVariant.MENTION)).badge)
        assertEquals(BadgeTone.GROUP_MENTION, look(NONE.copy(count = 1u, variant = BadgeVariant.GROUP_MENTION)).badge?.tone)
        assertEquals(BadgeTone.THREAD, look(NONE.copy(count = 2u, variant = BadgeVariant.THREAD)).badge?.tone)
        assertEquals(BadgeTone.UNREAD, look(NONE.copy(count = 2u, variant = BadgeVariant.UNREAD)).badge?.tone)
        assertEquals(BadgeTone.MUTED, look(NONE.copy(count = 2u, variant = BadgeVariant.MUTED)).badge?.tone)
        // A variant without a count draws nothing: only `count > 0` makes a badge.
        assertNull(look(NONE.copy(variant = BadgeVariant.MENTION)).badge)
    }

    @Test
    fun boldFollowsHighlightedAlone() {
        assertTrue(look(NONE.copy(highlighted = true)).bold)
        assertFalse(look(NONE.copy(marked = true)).bold)
        assertFalse(look(NONE.copy(count = 4u, variant = BadgeVariant.MENTION)).bold)
    }

    @Test
    fun aChannelUnreadWithoutANumberIsBoldWithNoBadgeAndNoDot() {
        // The Rocket.Chat scheme for a plain channel message (docs/mobile.md): no count, no
        // variant, highlighted and marked.
        val l = look(NONE.copy(highlighted = true, marked = true))
        assertTrue(l.bold)
        assertNull(l.badge)
        assertNull(l.dot)
    }

    @Test
    fun theDotShowsOnlyWhenTheRowHasOneAndNoBadge() {
        assertEquals(BadgeTone.UNREAD, look(NONE.copy(dot = true, variant = BadgeVariant.UNREAD)).dot)
        assertEquals(BadgeTone.MENTION, look(NONE.copy(dot = true, variant = BadgeVariant.MENTION)).dot)
        assertNull(look(NONE.copy(marked = true, highlighted = true)).dot)
        // Both set (the facade does not send that): the number wins.
        val both = look(NONE.copy(count = 1u, dot = true, variant = BadgeVariant.UNREAD))
        assertNull(both.dot)
        assertEquals(1uL, both.badge?.count)
    }

    @Test
    fun aMutedRoomWithAMentionKeepsItsRedNumberAndTheBellMark() {
        val l = RowRules.look(
            row("r", muted = true, indicator = NONE.copy(count = 2u, variant = BadgeVariant.MENTION, highlighted = true)),
        )
        assertEquals(Badge(2u, BadgeTone.MENTION), l.badge)
        assertEquals(listOf(RowMark.MUTED), l.marks)
        assertTrue(l.bold)
    }

    @Test
    fun eachQuietMarkComesFromItsOwnField() {
        assertEquals(emptyList<RowMark>(), RowRules.look(row("r")).marks)
        assertEquals(listOf(RowMark.FAVORITE), RowRules.look(row("r", favorite = true)).marks)
        assertEquals(listOf(RowMark.MUTED), RowRules.look(row("r", muted = true)).marks)
        assertEquals(listOf(RowMark.DRAFT), RowRules.look(row("r", draft = true)).marks)
        assertEquals(listOf(RowMark.ENCRYPTED), RowRules.look(row("r", encrypted = true)).marks)
        assertEquals(listOf(RowMark.INVITED), RowRules.look(row("r", invited = true)).marks)
        val all = row("r", favorite = true, muted = true, draft = true, encrypted = true, invited = true)
        assertEquals(RowMark.entries - setOf(RowMark.NOT_SENT, RowMark.WAITING), RowRules.look(all).marks)
        // What was not sent stands where the draft does, and in its stead.
        for ((unsent, mark) in listOf(UnsentMark.FAILED to RowMark.NOT_SENT, UnsentMark.WAITING to RowMark.WAITING)) {
            assertEquals(
                listOf(RowMark.FAVORITE, RowMark.MUTED, mark, RowMark.ENCRYPTED, RowMark.INVITED),
                RowRules.look(all.copy(unsent = unsent)).marks,
            )
        }
    }

    @Test
    fun everyKindHasItsIconAndPresenceOnlyForADirectMessage() {
        val kinds = mapOf(
            RoomKind.Channel to KindIcon.CHANNEL,
            RoomKind.Private to KindIcon.PRIVATE,
            RoomKind.Direct to KindIcon.DIRECT,
            RoomKind.GroupDirect to KindIcon.GROUP_DIRECT,
            RoomKind.Discussion to KindIcon.DISCUSSION,
            RoomKind.Team(false) to KindIcon.TEAM,
            RoomKind.Team(true) to KindIcon.PRIVATE_TEAM,
            RoomKind.Omnichannel to KindIcon.OMNICHANNEL,
        )
        for ((kind, icon) in kinds) assertEquals(icon, RowRules.look(row("r", kind = kind)).kind)
        assertEquals(PresenceStatus.AWAY, RowRules.look(row("d", kind = RoomKind.Direct, dm = PresenceStatus.AWAY)).presence)
        // A status on another kind (the facade sends none) is not drawn.
        assertNull(RowRules.look(row("g", kind = RoomKind.GroupDirect, dm = PresenceStatus.ONLINE)).presence)
        assertNull(RowRules.look(row("d", kind = RoomKind.Direct)).presence)
    }

    @Test
    fun kindsMarksAndPresenceHaveGeneratedNames() {
        val texts = KindIcon.entries.map(RowRules::kindText) + RowMark.entries.map(RowRules::markText) +
            PresenceStatus.entries.map(RowRules::presenceText)
        texts.forEach(::assertResolvable)
        assertEquals(texts.size, texts.map { it.key }.toSet().size)
    }

    @Test
    fun aFoldedSectionShowsTheFacadesMark() {
        // The facade computes it for the scheme in force (rooms that hide their unread state
        // skipped, which a row cannot tell): a number, or the Rustket scheme's dot.
        val count = section("c", row("a"), folded = FoldedMark(4u, BadgeVariant.MENTION, dot = false, rooms = 3u))
        assertEquals(FoldMark.Count(4u, BadgeTone.MENTION), SectionRules.foldMark(count))
        val dot = section("d", row("a"), folded = FoldedMark(0u, BadgeVariant.GROUP_MENTION, dot = true, rooms = 2u))
        assertEquals(FoldMark.Dot(BadgeTone.GROUP_MENTION, 2), SectionRules.foldMark(dot))
        // Rows that look unread do not make a mark the facade did not give.
        val unread = row("u", indicator = NONE.copy(count = 2u, variant = BadgeVariant.UNREAD, marked = true))
        assertNull(SectionRules.foldMark(section("n", unread)))
        // Only a folded header shows it.
        val list = snapshot(1u, "", section("c", unread, folded = FoldedMark(2u, BadgeVariant.UNREAD, false, 1u)))
        val header = { folded: Set<String> -> RoomListView.of(list, folded).items.first() as RoomItem.Header }
        assertEquals(FoldMark.Count(2u, BadgeTone.UNREAD), header(setOf("c")).mark)
        assertNull(header(emptySet()).mark)
    }

    @Test
    fun theViewKeepsSectionsInOrderWithStableKeysAndHidesFoldedRooms() {
        val list = snapshot(
            5u,
            "",
            section("favorites", row("f1"), kind = SectionKind.FAVORITES),
            section(
                "channels",
                row("c1", indicator = NONE.copy(count = 1u, variant = BadgeVariant.MENTION)),
                row("c2"),
                folded = FoldedMark(1u, BadgeVariant.MENTION, dot = false, rooms = 1u),
            ),
        )
        val open = RoomListView.of(list, emptySet())
        assertEquals(listOf("s:favorites", "r:f1", "s:channels", "r:c1", "r:c2"), open.items.map { it.key })
        assertEquals(3, open.roomCount)
        val folded = RoomListView.of(list, setOf("channels"))
        assertEquals(listOf("s:favorites", "r:f1", "s:channels"), folded.items.map { it.key })
        val header = folded.items.last() as RoomItem.Header
        assertTrue(header.folded)
        assertEquals(FoldMark.Count(1u, BadgeTone.MENTION), header.mark)
        // Folded rooms are still in the list (a link, the room screen find them).
        assertEquals("c2", folded.row("c2")?.rid)
        assertEquals(3, folded.roomCount)
        // An open section carries no mark.
        assertNull((open.items[2] as RoomItem.Header).mark)
    }

    @Test
    fun aSearchShowsItsMatchesInSectionsFoldedBeforeIt() {
        val found = snapshot(6u, "gen", section("channels", row("c1", name = "general")))
        // Folded without a search: the search's list still shows the match.
        val view = RoomListView.of(found, folded = setOf("channels"), searchFolded = emptySet())
        assertEquals(listOf("s:channels", "r:c1"), view.items.map { it.key })
        // Folded during the search: only for the search.
        val folded = RoomListView.of(found, folded = emptySet(), searchFolded = setOf("channels"))
        assertEquals(listOf("s:channels"), folded.items.map { it.key })
        // The list without a filter keeps its own folds.
        val all = snapshot(7u, "", section("channels", row("c1")))
        assertEquals(listOf("s:channels"), RoomListView.of(all, setOf("channels"), emptySet()).items.map { it.key })
        assertEquals(listOf("s:channels", "r:c1"), RoomListView.of(all, emptySet(), setOf("channels")).items.map { it.key })
    }

    @Test
    fun eachUserOfAWorkspaceHasTheirOwnFolds() {
        val m = FoldMemory()
        // The first user keeps what is folded (folded before the sign-in was noticed).
        assertNull(m.signedIn("alice", setOf("channels")))
        // The same user again (another state, a sign-in after a sign-out): unchanged.
        assertNull(m.signedIn("alice", setOf("channels")))
        // Bob does not get alice's folds; alice gets hers back.
        assertEquals(emptySet<String>(), m.signedIn("bob", setOf("channels")))
        assertEquals(setOf("channels"), m.signedIn("alice", setOf("direct")))
        assertEquals(setOf("direct"), m.signedIn("bob", setOf("channels")))
    }

    @Test
    fun aCopiedViewKeepsItsRooms() {
        val view = RoomListView.of(snapshot(3u, "", section("channels", row("a"))), emptySet())
        assertEquals("a", view.copy(filter = "x").row("a")?.rid)
    }

    @Test
    fun aRoomInTwoSectionsGetsTwoKeys() {
        val list = snapshot(1u, "", section("unread", row("x")), section("channels", row("x")))
        val keys = RoomListView.of(list, emptySet()).items.map { it.key }
        assertEquals(keys.size, keys.toSet().size)
    }

    @Test
    fun aListBelongsToItsFilter() {
        val all = RoomListView.of(snapshot(3u, "", section("channels", row("a"))), emptySet())
        val found = RoomListView.of(snapshot(4u, "ab", section("channels", row("ab"))), emptySet())
        val none = RoomListView.of(snapshot(5u, "zz"), emptySet())
        assertEquals(ListContent.Rooms(all), ListRules.content(all, ""))
        // The unfiltered list is not the result of a search, nor the reverse.
        assertEquals(ListContent.Searching, ListRules.content(all, "ab"))
        assertEquals(ListContent.Searching, ListRules.content(found, ""))
        assertEquals(ListContent.Searching, ListRules.content(found, "abc"))
        assertEquals(ListContent.Rooms(found), ListRules.content(found, " ab "))
        val notLoaded = RoomListView.of(snapshot(5u, "zz", loaded = false), emptySet())
        assertEquals(ListContent.NothingFound, ListRules.content(notLoaded, "zz"))
        assertEquals(ListContent.NothingFound, ListRules.content(none, "zz"))
    }

    @Test
    fun aSearchDuringTheVeryFirstLoadWaitsForTheRooms() {
        // The lists of one sign-in in their order, each with whether a room could be found by then.
        var knows = false
        fun next(list: RoomListSnapshot): ListContent {
            knows = ListRules.knowsRooms(list, knows)
            return ListRules.content(RoomListView.of(list, emptySet(), knows = knows), list.filter)
        }
        assertEquals(ListContent.Loading, next(snapshot(1u, "", loaded = false)))
        assertEquals(ListContent.Searching, next(snapshot(2u, "zz", loaded = false)))
        // The rooms came: now nothing matches.
        assertEquals(ListContent.NothingFound, next(snapshot(3u, "zz")))
        // Signed out and in again: another first load.
        assertEquals(ListContent.Loading, next(snapshot(4u, "", loaded = false)))
        assertEquals(ListContent.Searching, next(snapshot(5u, "zz", loaded = false)))
        // Saved rooms can be searched before the load, by a list of them or by one of the matches.
        next(snapshot(6u, "", section("channels", row("a")), loaded = false))
        assertEquals(ListContent.NothingFound, next(snapshot(7u, "zz", loaded = false)))
        next(snapshot(8u, "", loaded = false))
        next(snapshot(9u, "a", section("channels", row("a")), loaded = false))
        assertEquals(ListContent.NothingFound, next(snapshot(10u, "az", loaded = false)))
    }

    @Test
    fun anEmptyListIsNoRoomsOnlyOnceTheFirstLoadHasFinished() {
        // The facade's `loaded`: the list was computed after the account's first load.
        val loading = RoomListView.of(snapshot(2u, "", loaded = false), emptySet())
        val loaded = RoomListView.of(snapshot(3u, ""), emptySet())
        assertFalse(loading.loaded)
        assertTrue(loaded.loaded)
        assertEquals(ListContent.Loading, ListRules.content(RoomListView.EMPTY, ""))
        assertEquals(ListContent.Loading, ListRules.content(loading, ""))
        assertEquals(ListContent.NoRooms, ListRules.content(loaded, ""))
        // Not computed yet for a search either.
        assertEquals(ListContent.Searching, ListRules.content(RoomListView.EMPTY.copy(filter = "a"), "a"))
        // A link to a room the list will hold waits instead of "not in your list".
        val request = RoomRequest("s", "R1", null)
        assertEquals(RoomRequestDecision.Wait, RoomRequestRules.decide(request, loading, true))
        assertEquals(RoomRequestDecision.NotFound, RoomRequestRules.decide(request, loaded, true))
    }

    private fun state(
        phase: AccountPhase = AccountPhase.SignedIn,
        connection: Connection = Connection.Online,
        sync: SyncStatus = SyncStatus.Idle,
        user: String? = "u1",
        saved: SavedData? = null,
    ) = AccountSnapshot(
        1u, "s1", phase, connection, sync, user?.let { Me(it, null, null, PresenceStatus.ONLINE, null) }, null,
        Abilities(false, false, false, false, false), saved, Encryption.Off,
        push = PushState(PushStatus.NO_TOKEN, null),
    )

    @Test
    fun aWaitingLinkKeepsWaitingUntilItsRoomCanBeDecided() = runBlocking<Unit> {
        val views = MutableStateFlow(RoomListView.EMPTY)
        val signedIn = MutableStateFlow(false)
        val request = RoomRequest("s", "R1", null)
        val decided = async(Dispatchers.Default) { RoomRequestResolver.await(request, views, signedIn) }
        signedIn.value = true
        // A list from before the first load: still waiting.
        views.value = RoomListView.of(snapshot(1u, "", loaded = false), emptySet())
        // A fixed wait only bounds the window in which no decision may come.
        Thread.sleep(200)
        assertFalse(decided.isCompleted)
        views.value = RoomListView.of(snapshot(2u, "", section("channels", row("R1"))), emptySet())
        assertEquals(RoomRequestDecision.Open("R1"), withTimeout(5_000) { decided.await() }.first)
    }

    @Test
    fun theStripWaitsForWhatUsuallyPassesInAMoment() {
        assertEquals(ListRules.QUIET_STRIP_MS, ListRules.stripDelayMs(state(phase = AccountPhase.Suspended, connection = Connection.Offline)))
        assertEquals(ListRules.QUIET_STRIP_MS, ListRules.stripDelayMs(state(connection = Connection.Connecting)))
        assertEquals(
            ListRules.QUIET_STRIP_MS,
            ListRules.stripDelayMs(state(connection = Connection.Reconnecting(1u, 1_000u, ErrorInfo(ErrorKind.Network, null)))),
        )
        assertEquals(0L, ListRules.stripDelayMs(state(connection = Connection.Reconnecting(2u, 1_000u, ErrorInfo(ErrorKind.Network, null)))))
        assertEquals(0L, ListRules.stripDelayMs(state(connection = Connection.Failed(ErrorInfo(ErrorKind.Tls, "x")))))
        assertEquals(0L, ListRules.stripDelayMs(state(connection = Connection.Offline)))
        assertEquals(0L, ListRules.stripDelayMs(state(sync = SyncStatus.Retrying(1u, 3_000u, ErrorInfo(ErrorKind.Timeout, null)))))
        // The reason only from the second attempt on.
        val first = ListRules.strip(state(connection = Connection.Reconnecting(1u, 1_000u, ErrorInfo(ErrorKind.Network, null))), 0)
        assertEquals("connection.reconnecting", first.single().text.key)
    }

    // The offline cache's strip (docs/mobile.md, "Offline cache").

    private val at = SavedLine("11:04")
    private val noTime = SavedLine(null)

    private fun keys(lines: List<StatusLine>) = lines.map { it.text.key }

    @Test
    fun savedDataWhileConnectingIsOneLineWithoutRetry() {
        val connecting = ListRules.strip(state(connection = Connection.Connecting), 0, at).single()
        assertEquals("cache.updating_from", connecting.text.key)
        assertEquals(TextValue.Text("11:04"), connecting.text.args.single { it.name == "time" }.value)
        assertFalse(connecting.retry)
        assertNull(connecting.detail)
        assertEquals(listOf("cache.updating"), keys(ListRules.strip(state(connection = Connection.Connecting), 0, noTime)))
        // Online with the first load running (the facade's saved_data is still set).
        assertEquals(listOf("cache.updating_from"), keys(ListRules.strip(state(), 0, at)))
        // A failed sync's line stays.
        val retrying = state(sync = SyncStatus.Retrying(2u, 3_000u, ErrorInfo(ErrorKind.Timeout, null)))
        assertEquals(listOf("cache.updating_from", "mobile.sync.failed"), keys(ListRules.strip(retrying, 0, at)))
        ListRules.strip(state(connection = Connection.Connecting), 0, at).forEach { assertResolvable(it.text) }
        ListRules.strip(state(connection = Connection.Connecting), 0, noTime).forEach { assertResolvable(it.text) }
    }

    @Test
    fun savedDataWhileTheAccountCannotConnectGoesUnderTheConnectionsLine() {
        val reconnecting = ListRules.strip(state(connection = Connection.Reconnecting(3u, 5_000u, ErrorInfo(ErrorKind.Network, null))), 1_000, at)
        assertEquals(listOf("connection.reconnecting_reason", "mobile.cache.saved_from"), keys(reconnecting))
        assertTrue("the connection's retry stays", reconnecting[0].retry)
        assertEquals("mobile.connection.next_attempt", reconnecting[0].detail?.key)
        assertFalse(reconnecting[1].retry)
        assertEquals(TextValue.Text("11:04"), reconnecting[1].text.args.single { it.name == "time" }.value)
        assertEquals(listOf("connection.offline", "mobile.cache.saved_from"), keys(ListRules.strip(state(connection = Connection.Offline), 0, at)))
        val failed = ListRules.strip(state(connection = Connection.Failed(ErrorInfo(ErrorKind.Tls, "x"))), 0, noTime)
        assertEquals(listOf("connection.failed", "mobile.cache.saved"), keys(failed))
        val suspended = state(phase = AccountPhase.Suspended, connection = Connection.Offline)
        assertEquals(listOf("mobile.connection.suspended", "mobile.cache.saved_from"), keys(ListRules.strip(suspended, 0, at)))
        // Suspended while the facade still says connecting: the suspension's line, not "while connecting".
        val suspendedConnecting = state(phase = AccountPhase.Suspended, connection = Connection.Connecting)
        assertEquals(listOf("mobile.connection.suspended", "mobile.cache.saved"), keys(ListRules.strip(suspendedConnecting, 0, noTime)))
        (ListRules.strip(state(connection = Connection.Offline), 0, at) + failed).forEach { assertResolvable(it.text) }
    }

    @Test
    fun withoutSavedDataTheStripIsAsBefore() {
        assertEquals(emptyList<String>(), keys(ListRules.strip(state(), 0, null)))
        assertEquals(listOf("connection.connecting"), keys(ListRules.strip(state(connection = Connection.Connecting), 0, null)))
        assertEquals(listOf("connection.offline"), keys(ListRules.strip(state(connection = Connection.Offline), 0, null)))
    }

    @Test
    fun theRoomScreensStripShowsOnlyWithASavedLine() {
        // Not online and nothing saved: the room screen has no strip, the list has its line.
        assertEquals(emptyList<String>(), keys(ListRules.strip(state(connection = Connection.Offline), 0, null, onlySaved = true)))
        val retrying = state(sync = SyncStatus.Retrying(2u, 3_000u, ErrorInfo(ErrorKind.Timeout, null)))
        assertEquals(emptyList<String>(), keys(ListRules.strip(retrying, 0, null, onlySaved = true)))
        // A saved line: the whole strip, the connection's line and retry included.
        val offline = ListRules.strip(state(connection = Connection.Failed(ErrorInfo(ErrorKind.Network, null))), 0, noTime, onlySaved = true)
        assertEquals(listOf("connection.failed", "mobile.cache.saved"), keys(offline))
        assertTrue(offline[0].retry)
        assertEquals(listOf("cache.updating"), keys(ListRules.strip(state(connection = Connection.Connecting), 0, noTime, onlySaved = true)))
    }

    @Test
    fun savedDataWhileOnlineWaitsAsAConnectionDoes() {
        // A cold start with a network replaces the saved data within a moment: no flash.
        assertEquals(ListRules.QUIET_STRIP_MS, ListRules.stripDelayMs(state(), at))
        assertEquals(ListRules.QUIET_STRIP_MS, ListRules.stripDelayMs(state(connection = Connection.Connecting), at))
        assertEquals(0L, ListRules.stripDelayMs(state(connection = Connection.Offline), at))
        assertEquals(0L, ListRules.stripDelayMs(state(connection = Connection.Failed(ErrorInfo(ErrorKind.Tls, "x"))), noTime))
        assertEquals(0L, ListRules.stripDelayMs(state(sync = SyncStatus.Retrying(1u, 3_000u, ErrorInfo(ErrorKind.Timeout, null))), at))
        assertEquals(0L, ListRules.stripDelayMs(state()))
    }

    @Test
    fun theListStaysWhenTheFirstVisibleRoomMovesAway() {
        val old = listOf("s:c", "r:a", "r:b", "r:x", "r:y", "r:z")
        // x, the first visible line, gets a message and goes to the top of its section.
        val moved = listOf("s:c", "r:x", "r:a", "r:b", "r:y", "r:z")
        assertEquals("r:y", ScrollAnchor.replacement(old, moved, firstIndex = 3))
        // A room added above, or another room moving: Compose's rule keeps the place.
        assertNull(ScrollAnchor.replacement(old, listOf("s:c", "r:n") + old.drop(1), firstIndex = 3))
        assertNull(ScrollAnchor.replacement(old, listOf("s:c", "r:z", "r:a", "r:b", "r:x", "r:y"), firstIndex = 3))
        // A room moving into the place just above the first visible line.
        assertNull(ScrollAnchor.replacement(old, listOf("s:c", "r:a", "r:b", "r:z", "r:x", "r:y"), firstIndex = 3))
        // Gone from the list: Compose's rule.
        assertNull(ScrollAnchor.replacement(old, old - "r:x", firstIndex = 3))
    }

    @Test
    fun theReplacementStaysAtThePixelWhereItWas() {
        val old = listOf("s:c", "r:a", "r:b", "r:x", "r:y", "r:z")
        val moved = listOf("s:c", "r:x", "r:a", "r:b", "r:y", "r:z")
        // x (100 px) is scrolled 30 px past the top: y starts 70 px down. In the new list b is
        // above y; b is a room like x, so 100 px: b scrolled 30 px keeps y at 70 px.
        val sizes = mapOf("r:x" to 100, "r:y" to 100, "r:z" to 100)
        assertEquals(ScrollAnchor.Placement(3, 30), ScrollAnchor.placement(old, moved, 3, 30, sizes, "r:y"))
        // A header under the first room: it stays 40 px down, under the room now above it.
        val header = listOf("r:a", "r:x", "s:d", "r:y")
        val afterHeader = listOf("r:x", "r:a", "s:d", "r:y")
        assertEquals(
            ScrollAnchor.Placement(1, 60),
            ScrollAnchor.placement(header, afterHeader, 1, 60, mapOf("r:x" to 100, "s:d" to 40), "s:d"),
        )
        // The line above known from the screen wins over the guess.
        assertEquals(
            ScrollAnchor.Placement(1, 20),
            ScrollAnchor.placement(header, afterHeader, 1, 60, mapOf("r:x" to 100, "r:a" to 60), "s:d"),
        )
        // Not the line under the first one, or no line above it that big: no placement.
        assertNull(ScrollAnchor.placement(old, moved, 3, 30, sizes, "r:z"))
        assertNull(ScrollAnchor.placement(old, listOf("r:y", "r:x"), 3, 30, sizes, "r:y"))
        assertNull(ScrollAnchor.placement(old, listOf("s:c", "s:q", "r:y"), 3, 30, sizes, "r:y"))
    }

    @Test
    fun anOpenSearchWithAnEmptyFieldShowsTheAccountsFolds() {
        val list = snapshot(1u, "", section("c", row("a")))
        // Only a filtered list folds by the search's set; the rule toggleSection uses too.
        assertFalse(RoomListView.searchFolds(""))
        assertFalse(RoomListView.searchFolds("  "))
        assertTrue(RoomListView.searchFolds("a"))
        assertEquals(listOf("s:c"), RoomListView.of(list, setOf("c"), emptySet()).items.map { it.key })
        val filtered = snapshot(2u, "a", section("c", row("a")))
        assertEquals(listOf("s:c", "r:a"), RoomListView.of(filtered, setOf("c"), emptySet()).items.map { it.key })
        assertEquals(listOf("s:c"), RoomListView.of(filtered, emptySet(), setOf("c")).items.map { it.key })
    }

    @Test
    fun badgesKeepTheDesktopsColoursInBothThemes() {
        // rustket-ui theme.rs rc_sidebar_*: fixed, white digits, whatever the wallpaper.
        for (dark in listOf(false, true)) {
            assertEquals(BadgeColors(0xFFB43C4CL, 0xFFFFFFFFL), BadgePalette.of(BadgeTone.MENTION, dark))
            assertEquals(BadgeColors(0xFF955828L, 0xFFFFFFFFL), BadgePalette.of(BadgeTone.GROUP_MENTION, dark))
            assertEquals(BadgeColors(0xFF2C65BAL, 0xFFFFFFFFL), BadgePalette.of(BadgeTone.THREAD, dark))
            assertEquals(BadgeColors(0xFF6C737AL, 0xFFFFFFFFL), BadgePalette.of(BadgeTone.UNREAD, dark))
        }
        assertTrue(BadgePalette.of(BadgeTone.MUTED, false) != BadgePalette.of(BadgeTone.MUTED, true))
    }

    @Test
    fun badgesAndUnreadRowsSayWhatTheyMean() {
        // The number is the room's unread messages whatever the colour (1 mention + 2 plain = 3).
        BadgeTone.entries.forEach {
            assertEquals(text("sidebar.rc_unread", "count" to 3L), RowRules.badgeText(Badge(3u, it)))
            assertResolvable(RowRules.badgeText(Badge(3u, it)))
        }
        // The colour's meaning is said apart from the number.
        assertEquals(text("mobile.room_mark.mention"), RowRules.badgeKindText(Badge(3u, BadgeTone.MENTION)))
        assertEquals(text("mobile.room_mark.group_mention"), RowRules.badgeKindText(Badge(1u, BadgeTone.GROUP_MENTION)))
        assertEquals(text("mobile.room_mark.thread"), RowRules.badgeKindText(Badge(1u, BadgeTone.THREAD)))
        assertNull(RowRules.badgeKindText(Badge(2u, BadgeTone.UNREAD)))
        assertNull(RowRules.badgeKindText(Badge(2u, BadgeTone.MUTED)))
        // A folded section's mark by its colour alone.
        for (tone in BadgeTone.entries) assertEquals(RowRules.badgeKindText(Badge(1u, tone)), RowRules.badgeKindText(tone))
        BadgeTone.entries.mapNotNull { RowRules.badgeKindText(Badge(1u, it)) }.forEach(::assertResolvable)
        // Unread without a number (bold only): said; read: nothing; with a badge: the badge says it.
        assertEquals(text("mobile.room_mark.unread"), RowRules.unreadText(look(NONE.copy(highlighted = true, marked = true))))
        assertNull(RowRules.unreadText(look(NONE)))
        assertNull(RowRules.unreadText(look(NONE.copy(count = 1u, variant = BadgeVariant.MENTION, highlighted = true))))
        assertResolvable(text("mobile.room_mark.unread"))
    }

    @Test
    fun theStripShowsWhileTheSessionIsNotOnline() {
        assertEquals(emptyList<StatusLine>(), ListRules.strip(state(), 0))
        assertEquals(listOf("connection.connecting"), ListRules.strip(state(connection = Connection.Connecting), 0).map { it.text.key })
        assertEquals(
            listOf("mobile.connection.suspended"),
            ListRules.strip(state(phase = AccountPhase.Suspended, connection = Connection.Offline), 0).map { it.text.key },
        )
        val reconnecting = ListRules.strip(
            state(connection = Connection.Reconnecting(3u, 5_000u, ErrorInfo(ErrorKind.Network, null))),
            1_000,
        ).single()
        assertEquals("connection.reconnecting_reason", reconnecting.text.key)
        assertEquals("mobile.connection.next_attempt", reconnecting.detail?.key)
        assertTrue(reconnecting.retry)
        val retrying = ListRules.strip(state(sync = SyncStatus.Retrying(2u, 3_000u, ErrorInfo(ErrorKind.Timeout, null))), 0)
        assertEquals(listOf("mobile.sync.failed"), retrying.map { it.text.key })
        ListRules.strip(state(connection = Connection.Failed(ErrorInfo(ErrorKind.Tls, "x"))), 0).forEach { assertResolvable(it.text) }
    }

    @Test
    fun theListHoldsStillWhileTouched() {
        val hold = ListHold("a")
        assertTrue(hold.offer("b"))
        assertEquals("b", hold.shown)
        assertFalse(hold.hold(true))
        assertFalse(hold.offer("c"))
        assertFalse(hold.offer("d"))
        assertEquals("b", hold.shown)
        // Released: the newest, not every one in between.
        assertTrue(hold.hold(false))
        assertEquals("d", hold.shown)
        assertFalse(hold.hold(false))
    }

    private val loadedList = RoomListView.of(
        snapshot(
            9u,
            "",
            section("channels", row("R1", name = "general"), row("R2", name = "news", kind = RoomKind.Private)),
            section("direct", row("D1", name = "Bob Builder", roomName = "bob", kind = RoomKind.Direct)),
            section("teams", row("T1", name = "Big Team", roomName = "big-team", kind = RoomKind.Team(false))),
        ),
        emptySet(),
    )

    @Test
    fun aRoomLinkOpensByIdOrByNameOnceTheListHasIt() {
        assertEquals(RoomRequestDecision.Open("R2"), RoomRequestRules.decide(RoomRequest("s", "R2", null), loadedList, true))
        assertEquals(
            RoomRequestDecision.Open("R1"),
            RoomRequestRules.decide(RoomRequest("s", null, "channel/general"), loadedList, true),
        )
        assertEquals(
            RoomRequestDecision.Open("R2"),
            RoomRequestRules.decide(RoomRequest("s", "unknown", "group/news/some-message?msg=m1"), loadedList, true),
        )
        // By the room's own name (`room_name`), not only what is shown: a direct message by the
        // other user's user name, a team by its name.
        assertEquals(RoomRequestDecision.Open("D1"), RoomRequestRules.decide(RoomRequest("s", null, "direct/bob"), loadedList, true))
        assertEquals(RoomRequestDecision.Open("T1"), RoomRequestRules.decide(RoomRequest("s", null, "channel/big-team"), loadedList, true))
        // Rocket.Chat's own address of a direct message names it by its id: `direct/<rid>`.
        assertEquals(RoomRequestDecision.Open("D1"), RoomRequestRules.decide(RoomRequest("s", null, "direct/D1"), loadedList, true))
        assertEquals(RoomRequestDecision.Open("D1"), RoomRequestRules.decide(RoomRequest("s", null, "direct/D1?msg=m1"), loadedList, true))
        // A shown name opens nothing, and a path only a room of its kind.
        for (path in listOf("direct/Bob%20Builder", "channel/Big%20Team", "channel/bob", "group/D1", "direct/general", "direct/R1", "live/R1")) {
            assertEquals(path, RoomRequestDecision.NotFound, RoomRequestRules.decide(RoomRequest("s", null, path), loadedList, true))
        }
        assertEquals(RoomRequestDecision.NotFound, RoomRequestRules.decide(RoomRequest("s", null, "channel/nobody"), loadedList, true))
    }

    @Test
    fun aRoomLinkWaitsForTheFirstLoadAndForTheWholeList() {
        val request = RoomRequest("s", "R9", null)
        val loading = loadedList.copy(loaded = false)
        assertEquals(RoomRequestDecision.Wait, RoomRequestRules.decide(request, loading, signedIn = true))
        assertEquals(RoomRequestDecision.Wait, RoomRequestRules.decide(request, loadedList, signedIn = false))
        val filtered = loadedList.copy(filter = "gen")
        assertEquals(RoomRequestDecision.Wait, RoomRequestRules.decide(RoomRequest("s", "R1", null), filtered, true))
        assertEquals(RoomRequestDecision.NotFound, RoomRequestRules.decide(request, loadedList, signedIn = true))
        // Known while the load still runs: opens at once.
        assertEquals(RoomRequestDecision.Open("R1"), RoomRequestRules.decide(RoomRequest("s", "R1", null), loading, true))
    }

    @Test
    fun roomPathsGiveTheirName() {
        assertEquals("general", RoomRequestRules.nameOf("channel/general"))
        assertEquals("a b", RoomRequestRules.nameOf("/group/a%20b/"))
        assertEquals("тест", RoomRequestRules.nameOf("channel/%D1%82%D0%B5%D1%81%D1%82"))
        assertEquals("bob", RoomRequestRules.nameOf("direct/bob"))
        assertEquals("x", RoomRequestRules.nameOf("group/x?msg=abc"))
        assertNull(RoomRequestRules.nameOf("channel"))
        assertNull(RoomRequestRules.nameOf(null))
        assertEquals("100%", percentDecode("100%"))
        assertEquals("a+b", percentDecode("a+b"))
        // A sign is no hex digit: the escape stays as it is.
        assertEquals("%-1x", percentDecode("%-1x"))
        assertEquals("%+fz", percentDecode("%+fz"))
    }

    @Test
    fun theRoomScreenFindsItsRoomOrLeaves() {
        val tapped = row("R1", name = "old name")
        assertEquals(RoomScreenState.Shown(loadedList.row("R1")!!), RoomScreenRules.state("R1", loadedList, tapped))
        // Filtered away: the tapped row stays.
        val filtered = RoomListView.of(snapshot(10u, "zz"), emptySet())
        assertEquals(RoomScreenState.Shown(tapped), RoomScreenRules.state("R1", filtered, tapped))
        // After a restart: nothing tapped, the list not loaded yet.
        assertEquals(RoomScreenState.Waiting, RoomScreenRules.state("R1", RoomListView.EMPTY, null))
        assertEquals(RoomScreenState.Waiting, RoomScreenRules.state("R9", loadedList.copy(loaded = false), null))
        // Loaded and not there: left or deleted.
        assertEquals(RoomScreenState.Gone, RoomScreenRules.state("R9", loadedList, null))
        assertEquals(RoomScreenState.Gone, RoomScreenRules.state("R9", loadedList, row("R9")))
        // Archived while open: the list dropped it, its handle is still open: the room stays.
        assertEquals(RoomScreenState.Shown(row("R9")), RoomScreenRules.state("R9", loadedList, row("R9"), held = true))
        assertEquals(RoomScreenState.Gone, RoomScreenRules.state("R9", loadedList, row("R8"), held = true))
        assertEquals(RoomScreenState.Gone, RoomScreenRules.state("R9", loadedList, null, held = true))
    }

    @Test
    fun realNamesHaveThreeStates() {
        val prefs = RoomListPrefs(groupByType = true, unreadOnTop = false, sort = RoomSort.ACTIVITY, realNames = null)
        assertEquals(NameMode.SERVER, PrefsRules.nameMode(null))
        assertEquals(NameMode.FULL_NAMES, PrefsRules.nameMode(true))
        assertEquals(NameMode.USERNAMES, PrefsRules.nameMode(false))
        for (mode in NameMode.entries) {
            assertEquals(mode, PrefsRules.nameMode(PrefsRules.withNames(prefs, mode).realNames))
            assertResolvable(PrefsRules.nameText(mode))
        }
        assertEquals(true, PrefsRules.withNames(prefs, NameMode.FULL_NAMES).realNames)
        assertEquals(false, PrefsRules.withNames(prefs, NameMode.USERNAMES).realNames)
        assertNull(PrefsRules.withNames(prefs.copy(realNames = true), NameMode.SERVER).realNames)
        // The other fields stay.
        assertEquals(prefs.copy(sort = RoomSort.ALPHABETICAL), PrefsRules.withSort(prefs, RoomSort.ALPHABETICAL))
        RoomSort.entries.forEach { assertResolvable(PrefsRules.sortText(it)) }
    }
}
