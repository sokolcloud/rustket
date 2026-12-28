package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.AuthRejection
import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.LoginScreen
import io.github.sokolcloud.rustket.ffi.LostUnsent
import io.github.sokolcloud.rustket.ffi.ThreadFilter
import io.github.sokolcloud.rustket.ffi.TwoFactorMethod

/**
 * "Add server" opened on purpose; [id] tells one request from the next (a link's address).
 * [fromLink]: [prefill] is the address of a link's unknown server, which the screen says.
 */
data class AddServerRequest(val id: Long, val prefill: String?, val fromLink: Boolean = false) {
    /** "A link points to …": so that the user does not take the link's address for their own. */
    fun linkNotice(): LocalizedText? =
        prefill?.takeIf { fromLink }?.let { text("mobile.add_server.link_notice", "server" to it) }
}

/** A room opened from the list (its screen), of account [serverId]. */
data class OpenRoom(val serverId: String, val rid: String)

/**
 * A thread opened from room [rid] of account [serverId]: [id] is the message it was opened by
 * (the parent or a reply), [tmid] the thread's own id (its parent's), which keys its composer.
 */
data class OpenThread(val serverId: String, val rid: String, val id: String, val tmid: String = id) {
    val room: OpenRoom get() = OpenRoom(serverId, rid)
}

/** The thread list of room [rid] of account [serverId], over the room's screen. */
data class OpenThreadList(val serverId: String, val rid: String) {
    val room: OpenRoom get() = OpenRoom(serverId, rid)
}

/**
 * The search of room [rid]'s messages of account [serverId], over the room's screen. [front]: the
 * search is on screen; false while a hit of the room is shown in the room under it (Back from the
 * room brings the search back as it was).
 */
data class OpenSearch(val serverId: String, val rid: String, val front: Boolean = true) {
    val room: OpenRoom get() = OpenRoom(serverId, rid)
}

/** A screen over a room ([OpenPanels]): its details and the lists reached from them. */
enum class PanelKind {
    DETAILS,
    MEMBERS,
    PINNED,
    STARRED,
    MENTIONS,
    FILES,
    /** "Add users", over the members. */
    ADD_PEOPLE,
    /** The room's settings form ("Edit"), over the details. */
    EDIT,
    /** The room's notification settings, over the details (whose model it shares). */
    NOTIFICATIONS,
    /** The room's discussions, over the details. */
    DISCUSSIONS,
    /** The rooms of a team, over its main room's details. */
    CHANNELS,
    /** The form of a new discussion: over the list of discussions, or over the room for one of its messages. */
    START_DISCUSSION,
}

/**
 * The screens over room [rid] of account [serverId] ([NavState.panels]), the first opened first:
 * the last is on screen, Back returns to the one before it. [front]: they are on screen; false
 * while a message one of them led to is shown in the room under them (Back from the room brings
 * them back as they were). Never empty. [about]: the message a new discussion starts from
 * ([PanelKind.START_DISCUSSION]), null for one without.
 */
data class OpenPanels(val serverId: String, val rid: String, val kinds: List<PanelKind>, val front: Boolean = true, val about: String? = null) {
    val room: OpenRoom get() = OpenRoom(serverId, rid)
    val top: PanelKind get() = kinds.last()

    /** What the screen [kind] is about. */
    fun about(kind: PanelKind): String? = about.takeIf { kind == PanelKind.START_DISCUSSION }

    /** Without the last screen, or null when none is left. */
    fun popped(): OpenPanels? = with(kinds.dropLast(1))

    /** With [left] only, or null when none is left. */
    fun with(left: List<PanelKind>): OpenPanels? =
        if (left.isEmpty()) null else copy(kinds = left, about = about.takeIf { PanelKind.START_DISCUSSION in left })
}

/**
 * A room under the one on screen ([NavState.below]): what it showed when a room was opened from
 * inside it (a mention, a link), so that Back returns there: the room, the thread or the thread
 * list that was over it, its search and the screens of its details.
 */
data class RoomLayer(
    val room: OpenRoom,
    val thread: OpenThread? = null,
    val threadList: OpenThreadList? = null,
    val search: OpenSearch? = null,
    val panels: OpenPanels? = null,
)

/** What was over a room of the stack, as the saved state keeps it ([SavedNav.layers]): kinds and the search's text only. */
data class SavedLayer(
    val room: OpenRoom,
    val panels: OpenPanels? = null,
    val search: OpenSearch? = null,
    val searchText: String? = null,
    /** What the form on top of [panels] holds. */
    val words: FormWords? = null,
)

/** What the user chose to look at; the screen itself follows from this and the core's state. */
data class NavState(
    val selected: String? = null,
    /** The account shown until one is chosen ([ScreenRules.startAccount], set once at the start). Not saved. */
    val atStart: String? = null,
    val addServer: AddServerRequest? = null,
    val diagnostics: Boolean = false,
    /** The room on screen, over the room list of its account. */
    val room: OpenRoom? = null,
    /** The account screen of this server, over its room list. */
    val accountScreen: String? = null,
    /**
     * The thread on screen, over [room] (only while [room] is its room: [ScreenRules.normal]),
     * and over [threadList] when it was opened from the list.
     */
    val thread: OpenThread? = null,
    /** The room's thread list, over [room] (only while [room] is its room: [ScreenRules.normal]). */
    val threadList: OpenThreadList? = null,
    /**
     * The third-party notices, over the account screen of this server (only while that is
     * open: [ScreenRules.normal]). Not saved: after a process death the account screen shows.
     */
    val notices: String? = null,
    /**
     * The app's settings, over the account screen of this server (only while that is open:
     * [ScreenRules.normal]); the notices go over it. Saved: after a process death it shows again.
     */
    val appSettings: String? = null,
    /**
     * The own profile's screen, over the account screen of this server (only while that is open:
     * [ScreenRules.normal]). Saved: after a process death it shows again, without the edits.
     */
    val profile: String? = null,
    /**
     * A picture or video on its own screen, over the room or thread it was opened from (only
     * while that is on screen: [ScreenRules.normal]). A picture is saved by its place
     * ([SavedPicture]) and opens again once its message is there; a video is not.
     */
    val media: OpenMedia? = null,
    /**
     * A message's text on its own page, over the room or thread its menu was opened in (only
     * while that is on screen: [ScreenRules.normal]). Never saved.
     */
    val text: OpenText? = null,
    /**
     * The page that picks where a message goes, over the room or thread its menu was opened in (only
     * while that is on screen: [ScreenRules.normal]); or where what another app shared goes, over
     * whatever the workspace shows. Never saved.
     */
    val pick: OpenPick? = null,
    /**
     * A room being opened from a target (a search's row, the directory, a mention, a link), over
     * the room list of its account; it gives way to [room] once the facade answered. Not saved.
     */
    val opening: OpenTarget? = null,
    /** The directory of this server, over its room list. Not saved. */
    val directory: String? = null,
    /**
     * The search of every room's messages of this server, over its room list; rooms opened from
     * its hits go over it (Back returns to it). Saved with its text, never its results.
     */
    val searchAll: String? = null,
    /**
     * The "new direct message" screen or the form of a new channel or private group, over the
     * room list of its account. The form is saved with its fields; the direct message's screen
     * is not.
     */
    val create: OpenNew? = null,
    /**
     * The rooms under [room] (or under [opening] while a room opened from inside one opens), the
     * oldest first, all of [room]'s account: Back returns to the last ([ScreenRules.back]). With
     * [room] at most [ScreenRules.MAX_ROOMS] rooms, each once. Empty for a room opened from the
     * list, its search, the directory or "new".
     */
    val below: List<RoomLayer> = emptyList(),
    /**
     * The search of [room]'s messages (only while [room] is its room: [ScreenRules.normal]); a
     * thread opened from one of its hits goes over it. Saved with its text, never its hits.
     */
    val search: OpenSearch? = null,
    /**
     * The details of [room] and the lists reached from them (only while [room] is its room:
     * [ScreenRules.normal]), under [search] when both are there. Saved by their kinds.
     */
    val panels: OpenPanels? = null,
)

/**
 * What survives the process being killed in the background (the activity's saved state): the
 * workspace, the room on screen, the account screen, the thread and the thread list over the
 * room with the list's filter and search text ([listQuery]). Ids only, no name, no row's text.
 */
data class SavedNav(
    val selected: String?,
    val room: OpenRoom?,
    val accountScreen: String?,
    val thread: OpenThread? = null,
    val threadList: OpenThreadList? = null,
    val listQuery: ThreadQuery? = null,
    /** The form of a new channel or private group ([NavState.create]), never the direct message's screen. */
    val create: OpenNew? = null,
    /** That form's fields. */
    val form: FormFields? = null,
    /** The rooms under [room] ([NavState.below]), the oldest first, by id only. */
    val below: List<OpenRoom> = emptyList(),
    /** The search over [room] ([NavState.search]) and the text in its field; never a hit. */
    val search: OpenSearch? = null,
    val searchText: String? = null,
    /** The screens of the details over [room] ([NavState.panels]), by their kinds. */
    val panels: OpenPanels? = null,
    /** What was over the rooms of [below] (their search with its text, their panels); a room without an entry had nothing. */
    val layers: List<SavedLayer> = emptyList(),
    /** The search of every room ([NavState.searchAll]) and the text in its field; never a result. */
    val searchAll: String? = null,
    val searchAllText: String? = null,
    /** The user's edits in the settings form over [room] ([PanelKind.EDIT] on top of [panels]): the form's own field texts only. */
    val settings: SettingsEdits? = null,
    /** What the form of a new discussion over [room] holds ([PanelKind.START_DISCUSSION] on top of [panels]). */
    val discussion: DiscussionFields? = null,
    /** The app's settings over [accountScreen] ([NavState.appSettings]). */
    val appSettings: String? = null,
    /** The own profile's screen over [accountScreen] ([NavState.profile]); never its edits. */
    val profile: String? = null,
    /** The viewer's picture over [room] or its [thread]. */
    val picture: SavedPicture? = null,
    /** Whose drafts and form words these are ([DraftOwners]): nobody else gets them. */
    val user: String? = null,
    /** Whose words [form] has: that of [create] may be over a room of another workspace. */
    val formUser: String? = null,
) {
    /** The workspace of [user]. */
    val owned: String? get() = room?.serverId ?: selected

    companion object {
        /**
         * [query]: what the open thread list shows (its session's), null without a list.
         * [preview]: the room on screen is one the user has not joined; it is not restored (its
         * handle is all the app knows of it): the room under it shows instead, or the room list.
         * [previews]: the rooms under it that are previews, left out the same way. An open under
         * way is not restored either: the room under it shows. [searchText]: what the field of
         * the search over the room holds. [layerTexts]: what the fields of the searches over the
         * rooms under it hold, [layerWords] the forms over them.
         */
        fun of(
            nav: NavState,
            query: ThreadQuery? = null,
            preview: Boolean = false,
            form: FormFields? = null,
            previews: Set<OpenRoom> = emptySet(),
            searchText: String? = null,
            layerTexts: Map<OpenRoom, String> = emptyMap(),
            searchAllText: String? = null,
            settings: SettingsEdits? = null,
            picture: SavedPicture? = null,
            discussion: DiscussionFields? = null,
            layerWords: Map<OpenRoom, FormWords> = emptyMap(),
        ): SavedNav {
            val top = nav.room?.takeIf { !preview }
            val under = nav.below.map { it.room }.filter { it !in previews }
            val room = top ?: under.lastOrNull()
            val below = if (top != null) under else under.dropLast(1)
            val create = nav.create?.takeIf { it.kind != NewKind.DIRECT }
            val search = nav.search?.takeIf { top != null && it.room == top }
            val panels = nav.panels?.takeIf { top != null && it.room == top }
            // A room under a preview that comes to the top brings what was over it.
            val layers = nav.below.filter { it.room !in previews && (it.search != null || it.panels != null) }
                .map { SavedLayer(it.room, it.panels, it.search, layerTexts[it.room].takeIf { _ -> it.search != null }, layerWords[it.room].takeIf { _ -> it.panels != null }) }
            val topLayer = if (top == null) layers.firstOrNull { it.room == room } else null
            return SavedNav(
                nav.selected,
                room,
                nav.accountScreen,
                nav.thread?.takeIf { top != null },
                nav.threadList?.takeIf { top != null },
                query?.takeIf { top != null && nav.threadList != null },
                create,
                form?.takeIf { create != null },
                below,
                search ?: topLayer?.search,
                if (search != null) searchText else topLayer?.searchText,
                panels ?: topLayer?.panels,
                layers.filter { it.room in below },
                nav.searchAll,
                searchAllText?.takeIf { nav.searchAll != null },
                // Only for the form on top of the room's screens, and only what differs.
                settings?.takeIf { panels?.top == PanelKind.EDIT && !it.isEmpty } ?: topLayer?.words as? SettingsEdits,
                discussion?.takeIf { panels?.top == PanelKind.START_DISCUSSION } ?: topLayer?.words as? DiscussionFields,
                appSettings = nav.appSettings?.takeIf { it == nav.accountScreen },
                profile = nav.profile?.takeIf { it == nav.accountScreen },
                picture = picture?.takeIf { top != null },
            )
        }
    }

    /**
     * [nav] with this restored; a room or account screen only for the restored workspace, a
     * thread and a thread list only over their room.
     */
    fun applyTo(nav: NavState): NavState {
        val room = room?.takeIf { it.serverId == selected }
        return ScreenRules.normal(
            nav.copy(
                selected = selected,
                room = room,
                accountScreen = accountScreen?.takeIf { it == selected },
                appSettings = appSettings?.takeIf { it == selected && it == accountScreen },
                profile = profile?.takeIf { it == selected && it == accountScreen },
                thread = thread,
                threadList = threadList,
                create = create?.takeIf { it.serverId == selected && it.kind != NewKind.DIRECT },
                below = if (room == null) {
                    emptyList()
                } else {
                    ScreenRules.bounded(
                        below.filter { it.serverId == selected && it != room }.distinct().map { r ->
                            val over = layers.firstOrNull { it.room == r }
                            RoomLayer(r, search = over?.search?.takeIf { it.room == r }, panels = over?.panels?.takeIf { it.room == r && it.kinds.isNotEmpty() })
                        },
                    )
                },
                search = search?.takeIf { it.room == room },
                panels = panels?.takeIf { it.room == room && it.kinds.isNotEmpty() },
                searchAll = searchAll?.takeIf { it == selected },
            ),
        )
    }
}

sealed interface Screen {
    data object Starting : Screen

    data class StartFailed(val error: LocalizedText) : Screen

    /** [cancellable]: there is a server to go back to. */
    data class AddServer(val request: AddServerRequest, val cancellable: Boolean) : Screen

    data class Restoring(val serverId: String) : Screen

    data class WaitingForSecrets(val serverId: String) : Screen

    data class Login(val serverId: String) : Screen

    /** The room list: signed in, or signed in while the app is suspended. */
    data class Home(val serverId: String) : Screen

    /** A room opened from the list (signed in or suspended). */
    data class Room(val serverId: String, val rid: String) : Screen

    /** A room being opened from a target: "Opening…", or why it could not be opened. */
    data class Opening(val serverId: String, val opening: OpenTarget) : Screen

    /** The server's directory of channels, people and teams. */
    data class Directory(val serverId: String) : Screen

    /** The search of every room's messages ([NavState.searchAll]). */
    data class SearchAll(val serverId: String) : Screen

    /** A new direct message, or the form of a new channel or private group. */
    data class New(val serverId: String, val kind: NewKind) : Screen

    /** The room's thread list over its room ([OpenThreadList]). */
    data class ThreadList(val serverId: String, val rid: String) : Screen {
        val key: OpenThreadList get() = OpenThreadList(serverId, rid)
    }

    /** The search of a room's messages over its room ([OpenSearch]). */
    data class Search(val serverId: String, val rid: String) : Screen {
        val room: OpenRoom get() = OpenRoom(serverId, rid)
    }

    /** A screen of the room's details over its room ([OpenPanels]): the details, or a list reached from them. */
    data class Panel(val serverId: String, val rid: String, val kind: PanelKind, val about: String? = null) : Screen {
        val room: OpenRoom get() = OpenRoom(serverId, rid)
        val key: PanelKey get() = PanelKey(room, kind, about)
    }

    /** A thread over its room ([OpenThread]), or over the room's thread list, search or details. */
    data class Thread(val serverId: String, val rid: String, val id: String, val tmid: String = id) : Screen {
        val key: OpenThread get() = OpenThread(serverId, rid, id, tmid)
    }

    /** Who is signed in where, sign-out, removing the workspace (signed in or suspended). */
    data class Account(val serverId: String) : Screen

    /** The app's settings (shared by every account), over the account screen. */
    data class AppSettings(val serverId: String) : Screen

    /** The own profile and avatar, over the account screen. */
    data class Profile(val serverId: String) : Screen

    /** The app's third-party notices, over the account screen or the app's settings over it. */
    data class Notices(val serverId: String) : Screen

    /** A picture full screen, over its room or thread. */
    data class Viewer(val media: OpenMedia) : Screen

    /** A video's player, over its room or thread. */
    data class Video(val media: OpenMedia) : Screen

    /** A message's text to select from, over its room or thread. */
    data class SelectText(val text: OpenText) : Screen

    /** The page that picks the room or person a message goes to, over the message's room or thread. */
    data class Pick(val pick: OpenPick) : Screen

    data class Failed(val serverId: String, val error: ErrorInfo) : Screen

    data object Diagnostics : Screen

    /**
     * The terms of use, until they are accepted ([TermsRules]): a screen of the whole window,
     * never beside the room list, before every other screen but the start's.
     */
    data object Terms : Screen

    /**
     * The age check closed the app ([AgeModel]), for [why]: a screen of the whole window, before
     * the terms and every other screen but the start's.
     */
    data class AgeClosed(val why: AgeReason) : Screen {
        override fun toString(): String = "AgeClosed"
    }
}

object ScreenRules {
    /**
     * [nav] with a thread and a thread list only over their own room (a room left or changed
     * takes them along), the notices, the app's settings and the profile only over their account screen.
     */
    fun normal(nav: NavState): NavState {
        var n = if (nav.thread == null || nav.thread.room == nav.room) nav else nav.copy(thread = null)
        if (n.threadList != null && n.threadList.room != n.room) n = n.copy(threadList = null)
        if (n.search != null && n.search.room != n.room) n = n.copy(search = null)
        if (n.panels != null && (n.panels.room != n.room || n.panels.kinds.isEmpty())) n = n.copy(panels = null)
        if (n.media != null && !mediaOver(n, n.media)) n = n.copy(media = null)
        if (n.text != null && !pageOver(n, n.text.room, n.text.thread)) n = n.copy(text = null)
        if (n.pick != null && !pickOver(n, n.pick)) n = n.copy(pick = null)
        n = normalBelow(n)
        if (n.appSettings != null && n.appSettings != n.accountScreen) n = n.copy(appSettings = null)
        if (n.profile != null && n.profile != n.accountScreen) n = n.copy(profile = null)
        return if (n.notices == null || n.notices == n.accountScreen) n else n.copy(notices = null)
    }

    /** The rooms under the room (or the open) on screen: only of its account, never it, each once, bounded; none under the list. */
    private fun normalBelow(nav: NavState): NavState {
        if (nav.below.isEmpty()) return nav
        val serverId = nav.room?.serverId ?: nav.opening?.serverId ?: return nav.copy(below = emptyList())
        val seen = HashSet<OpenRoom>()
        nav.room?.let { seen += it }
        // The newest layer of a room wins (the oldest are dropped first).
        val kept = nav.below.asReversed().filter { it.room.serverId == serverId && seen.add(it.room) }.asReversed()
        val below = bounded(kept)
        return if (below == nav.below) nav else nav.copy(below = below)
    }

    /** At most this many rooms on the stack, the one on screen included ([NavState.below]). */
    const val MAX_ROOMS = 8

    /** [below] without its oldest rooms beyond [MAX_ROOMS] with the one on screen. */
    fun bounded(below: List<RoomLayer>): List<RoomLayer> = if (below.size < MAX_ROOMS) below else below.takeLast(MAX_ROOMS - 1)

    /** [nav]'s room on screen as it is (with its thread or thread list) put under the next one. */
    private fun pushed(nav: NavState): List<RoomLayer> {
        val room = nav.room ?: return nav.below
        val layer = RoomLayer(
            room,
            nav.thread?.takeIf { it.room == room },
            nav.threadList?.takeIf { it.room == room },
            nav.search?.takeIf { it.room == room },
            nav.panels?.takeIf { it.room == room },
        )
        return bounded(nav.below.filter { it.room != room } + layer)
    }

    /**
     * [nav] with [opening] on screen over its account's room list; [over]: opened from inside the
     * room on screen (a mention, a link), which goes under it so that Back returns there (only a
     * room of the same account; otherwise, and for a room opened from the list, its search, the
     * directory or "new", what was over the list is replaced).
     */
    fun opening(nav: NavState, opening: OpenTarget, over: Boolean = false): NavState = nav.copy(
        selected = opening.serverId,
        opening = opening,
        room = null,
        thread = null,
        threadList = null,
        accountScreen = null,
        addServer = null,
        diagnostics = false,
        pick = null,
        below = if (over && nav.room?.serverId == opening.serverId) pushed(nav) else emptyList(),
    )

    /**
     * The panels over [room] when a form with words ([written]) is on top of them, behind the room: Back from it
     * leads to what was written there.
     */
    private fun formBehind(nav: NavState, room: OpenRoom, written: (PanelKey) -> Boolean): OpenPanels? =
        (nav.below.map { it.panels } + nav.panels).lastOrNull { it != null && it.room == room }
            ?.takeIf { it.top in PanelRules.FORMS && written(PanelRules.top(it)) }?.copy(front = false)

    /** [nav] without the forms over [serverId]'s rooms and that of a new room there: another person signed in. */
    fun withoutForms(nav: NavState, serverId: String): NavState {
        fun drop(p: OpenPanels?): OpenPanels? = if (p?.serverId != serverId) p else p.with(p.kinds - PanelRules.FORMS)
        return nav.copy(
            create = nav.create?.takeIf { it.serverId != serverId },
            panels = drop(nav.panels),
            below = nav.below.map { it.copy(panels = drop(it.panels)) },
        )
    }

    /**
     * [nav] with what is only over the room or thread on screen closed, for a message that is shown there: its
     * picture, the text to select from, the choice of a room; the page of a share stays.
     */
    fun uncovered(nav: NavState): NavState = nav.copy(media = null, text = null, pick = nav.pick?.takeIf { it.shared != null })

    /**
     * [opening] opened room [rid]: its screen takes the place of "Opening…" (a room already under
     * it comes to the front from there: it is not opened twice); unchanged when [opening] is no
     * longer on screen. A form over it goes behind it ([formBehind]).
     */
    fun opened(nav: NavState, opening: OpenTarget, rid: String, written: (PanelKey) -> Boolean = { true }): NavState {
        if (nav.opening != opening) return nav
        val room = OpenRoom(opening.serverId, rid)
        return nav.copy(
            opening = null,
            room = room,
            thread = null,
            threadList = null,
            panels = formBehind(nav, room, written),
            below = nav.below.filter { it.room != room },
        )
    }

    /**
     * Whether [room] is on the stack ([NavState.room] or under it), so that opening it from inside
     * a room brings it to the front ([front]) instead of opening it again.
     */
    fun stacked(nav: NavState, room: OpenRoom): Boolean = nav.room == room || nav.below.any { it.room == room }

    /**
     * [nav] with [room] of the stack in front: the room on screen goes under it as it is; [room]
     * shows alone (no thread over it; a form goes behind it: [formBehind]). Unchanged for the room on screen or one not on the stack.
     */
    fun front(nav: NavState, room: OpenRoom, written: (PanelKey) -> Boolean = { true }): NavState {
        if (nav.room == room || nav.below.none { it.room == room }) return nav
        return nav.copy(
            room = room,
            thread = null,
            threadList = null,
            search = null,
            panels = formBehind(nav, room, written),
            media = null,
            text = null,
            pick = null,
            opening = null,
            below = pushed(nav).filter { it.room != room },
        )
    }

    /** [nav] with the room under the one on screen back on screen as it was; null when there is none. */
    fun pop(nav: NavState): NavState? {
        val layer = nav.below.lastOrNull() ?: return null
        return nav.copy(
            room = layer.room,
            thread = layer.thread,
            threadList = layer.threadList,
            search = layer.search,
            panels = layer.panels,
            media = null,
            text = null,
            pick = null,
            opening = null,
            below = nav.below.dropLast(1),
        )
    }

    /**
     * [nav] without [room], which the facade closed (deleted, left) or which could not be opened:
     * on screen, the room under it comes back (or the list); under it, it leaves the stack.
     */
    fun dropRoom(nav: NavState, room: OpenRoom): NavState =
        if (nav.room == room) {
            // The page over it that asks where a share goes stays.
            (pop(nav) ?: nav.copy(room = null)).copy(pick = nav.pick)
        } else {
            nav.copy(below = nav.below.filter { it.room != room })
        }

    /** Every room [nav] holds open: the one on screen and the ones under it. */
    fun stackRooms(nav: NavState): Set<OpenRoom> = nav.below.mapTo(HashSet()) { it.room }.also { set -> nav.room?.let { set += it } }

    /**
     * Start (or a created room) on the screen [from]: in one change the screen gives way to
     * [opening]; unchanged when [from] is no longer on the navigation (a second tap, or the
     * screen left meanwhile), so that one screen starts one open.
     */
    fun start(nav: NavState, from: OpenNew, opening: OpenTarget): NavState =
        if (nav.create != from) nav else opening(nav, opening).copy(create = null)

    /**
     * [nav] with what was over the room list dropped, for what the list opens (a row, a found
     * row, "new", the directory, search everywhere): the room and its thread, thread list,
     * search, panels, media, text, an open under way and the rooms below. Beside a room (two panes) the
     * new screen replaces it; on a phone nothing is over the list then.
     */
    fun fromList(nav: NavState): NavState {
        // The screen of the whole window that the room (or open) beside the list came from goes
        // with it; a workspace's screens with nothing of it over them stay as they were.
        val under = nav.selected?.takeIf { nav.room?.serverId == it || nav.opening?.serverId == it }
        return nav.copy(
            room = null,
            thread = null,
            threadList = null,
            search = null,
            panels = null,
            media = null,
            text = null,
            pick = null,
            opening = null,
            below = emptyList(),
            directory = nav.directory?.takeIf { it != under },
            searchAll = nav.searchAll?.takeIf { it != under },
            create = nav.create?.takeIf { it.serverId != under },
        )
    }

    /** The workspace whose room list [nav] puts in front (nothing over it), or null. */
    fun listInFront(nav: NavState): String? {
        val id = nav.selected ?: return null
        val covered = nav.addServer != null || nav.diagnostics || nav.accountScreen == id || nav.room?.serverId == id ||
            nav.opening?.serverId == id || nav.directory == id || nav.create?.serverId == id || nav.searchAll == id
        return id.takeUnless { covered }
    }

    /**
     * Whether [media] is over the screen [nav] shows: its room with its thread, or its room
     * alone (no thread, no thread list in front), with no account screen over it.
     */
    private fun mediaOver(nav: NavState, media: OpenMedia): Boolean =
        nav.room == media.room &&
            nav.accountScreen == null &&
            nav.thread == media.thread &&
            (
                media.thread != null ||
                    nav.threadList == null && nav.search?.front != true &&
                    // Over the room, or over its files (a picture or video opened from them).
                    (nav.panels?.front != true || nav.panels.top == PanelKind.FILES)
                )

    /** [nav] with [media] over its room or thread, while that is on screen. */
    fun openMedia(nav: NavState, media: OpenMedia): NavState =
        if (nav.media == null && mediaOver(nav, media)) nav.copy(media = media) else nav

    /** Whether [room] or its [thread] is the screen of [nav], with nothing else over it (but a message's page). */
    private fun pageOver(nav: NavState, room: OpenRoom, thread: OpenThread?): Boolean =
        nav.room == room &&
            nav.accountScreen == null &&
            nav.media == null &&
            nav.thread == thread &&
            (thread != null || nav.threadList == null && nav.search?.front != true && nav.panels?.front != true)

    /** [nav] with the picture [to] in the viewer in place of [from]; unchanged when that is no longer there. */
    fun turnPicture(nav: NavState, from: OpenMedia, to: OpenMedia): NavState = if (nav.media == from) nav.copy(media = to) else nav

    private fun pickOver(nav: NavState, pick: OpenPick): Boolean =
        pick.shared != null || pick.room != null && pageOver(nav, pick.room, pick.thread)

    /**
     * [nav] with the page over it that asks where a share goes ([OpenPick.share]). The page has a workspace
     * of its own: the one under it stays selected until a room is picked.
     */
    fun openShare(nav: NavState, pick: OpenPick): NavState = nav.copy(pick = pick)

    /** [nav] with [opening], the room picked on the page of a share, on screen; in another workspace it keeps what the page was over. */
    fun openPicked(nav: NavState, opening: OpenTarget): NavState {
        val elsewhere = opening.pick?.shared != null && nav.selected != opening.serverId
        val under = if (elsewhere) nav.copy(pick = null, opening = nav.opening?.takeIf { it.pick?.shared == null }) else null
        return opening(nav, if (under == null) opening else opening.copy(under = under), over = true)
    }

    /**
     * [nav] as the start left it; null once anything changed it, but a share's page: the share may have
     * started the process anew, and its page stays over the screen that comes back.
     */
    fun untouched(nav: NavState): NavState? {
        val start = NavState(atStart = nav.atStart)
        return start.takeIf { nav == start || nav.pick?.shared != null && nav.copy(pick = null) == start }
    }

    /** [nav] with [text]'s page over its room or thread, while that is on screen. */
    fun openText(nav: NavState, text: OpenText): NavState =
        if (nav.text == null && nav.pick == null && pageOver(nav, text.room, text.thread)) nav.copy(text = text) else nav

    /** [nav] with the page [pick] over its room or thread, while that is on screen. */
    fun openPick(nav: NavState, pick: OpenPick): NavState =
        if (nav.text == null && nav.pick == null && pickOver(nav, pick)) nav.copy(pick = pick) else nav

    /**
     * [nav] on the room list after [room] was marked unread from its screen: the room and what was over
     * and under it leave (beside the list, the room's pane); unchanged when it is no longer on screen.
     */
    fun markedUnread(nav: NavState, room: OpenRoom): NavState = if (nav.room == room) fromList(nav) else nav

    /** The thread [nav] holds open (over its room), null when none. */
    fun thread(nav: NavState): OpenThread? = normal(nav).thread

    /** The thread list [nav] holds open (over its room, maybe under a thread), null when none. */
    fun threadList(nav: NavState): OpenThreadList? = normal(nav).threadList

    /**
     * [nav] with thread [thread] on screen while its room is: opened from the room's thread list
     * ([fromList]) over the list, so that back returns to it; from the room over the room alone.
     */
    fun openThread(nav: NavState, thread: OpenThread, fromList: Boolean): NavState =
        if (nav.room != thread.room) {
            nav
        } else {
            nav.copy(thread = thread, threadList = if (fromList) nav.threadList?.takeIf { it.room == thread.room } else null)
        }

    /** [nav] with [serverId]'s room list on screen (a notification's tap whose room is not opened). */
    fun accountList(nav: NavState, serverId: String): NavState = requested(nav, OpenRoom(serverId, ""), null).copy(room = null)

    /**
     * [nav] with [room] (and its thread [tmid]) on screen for a notification, a notice's "open" or
     * a `rocketchat://` link: what was over the list is replaced, a search over it (also the same
     * room's), a picture and a message's text close, so that the room shows; a form goes behind it
     * ([formBehind]).
     */
    fun requested(nav: NavState, room: OpenRoom, tmid: String?, written: (PanelKey) -> Boolean = { true }): NavState = nav.copy(
        selected = room.serverId,
        room = room,
        accountScreen = null,
        thread = tmid?.let { OpenThread(room.serverId, room.rid, it, it) },
        threadList = null,
        opening = null,
        pick = null,
        addServer = null,
        diagnostics = false,
        below = emptyList(),
        search = null,
        panels = formBehind(nav, room, written),
        media = null,
        text = null,
    )

    /**
     * [nav] with the search of [room]'s messages on screen over it, while that room is on screen:
     * the search already there (behind a hit shown in the room) as it was, else a new one.
     */
    fun openSearch(nav: NavState, room: OpenRoom): NavState {
        if (nav.room != room) return nav
        val search = nav.search?.takeIf { it.room == room } ?: OpenSearch(room.serverId, room.rid)
        return nav.copy(search = search.copy(front = true), thread = null, threadList = null)
    }

    /**
     * [nav] with the room's own timeline in front of its search and its details (a message of the
     * room shown there); Back brings them back.
     */
    fun searchBehind(nav: NavState): NavState =
        nav.copy(search = nav.search?.copy(front = false), panels = nav.panels?.copy(front = false))

    /**
     * [nav] with the room's details on screen over it, while that room is on screen (its top
     * bar): only the details. They replace what was left behind the room (a list's or a search's
     * hit shown), so that Back from a hit opened later returns to the screen it was opened from.
     */
    fun openDetails(nav: NavState, room: OpenRoom): NavState {
        if (nav.room != room) return nav
        return nav.copy(
            panels = OpenPanels(room.serverId, room.rid, listOf(PanelKind.DETAILS)),
            search = nav.search?.takeIf { it.front },
            thread = null,
            threadList = null,
        )
    }

    /** [nav] with [kind] over the screen of the details on screen (an entry of the details); unchanged otherwise. */
    fun openPanel(nav: NavState, room: OpenRoom, kind: PanelKind): NavState {
        val panels = nav.panels?.takeIf { it.room == room && it.front && nav.room == room } ?: return nav
        if (kind == PanelKind.DETAILS || panels.top == kind) return nav
        val over = nav.search?.front == true || nav.thread != null || nav.threadList != null
        return if (over) nav else nav.copy(panels = panels.copy(kinds = panels.kinds + kind))
    }

    /**
     * [nav] with the form of a discussion about message [id] over [room], while the room's own
     * timeline is on screen (the message's menu): it takes the
     * place of the details left behind the room, as [openDetails]; Back returns to the message.
     */
    fun startDiscussion(nav: NavState, room: OpenRoom, id: String): NavState =
        if (!pageOver(nav, room, null)) {
            nav
        } else {
            nav.copy(panels = OpenPanels(room.serverId, room.rid, listOf(PanelKind.START_DISCUSSION), about = id))
        }

    /**
     * [nav] with the screen [kind] over [room]'s details closed wherever it is (a form that is
     * done): on top, under another of the room's screens, or in a layer under another room.
     */
    fun closePanel(nav: NavState, room: OpenRoom, kind: PanelKind): NavState {
        fun drop(p: OpenPanels?): OpenPanels? =
            if (p == null || p.room != room || kind !in p.kinds) p else p.with(p.kinds.filter { it != kind })
        if (drop(nav.panels) == nav.panels && nav.below.none { drop(it.panels) != it.panels }) return nav
        return nav.copy(panels = drop(nav.panels), below = nav.below.map { l -> l.copy(panels = drop(l.panels)) })
    }

    /** [nav] with the screens of [room]'s details closed (its room left, hidden). */
    fun closePanels(nav: NavState, room: OpenRoom): NavState = if (nav.panels?.room == room) nav.copy(panels = null) else nav

    /** [nav] with the thread list [list] over its room, while that room is on screen. */
    fun openThreadList(nav: NavState, list: OpenThreadList): NavState =
        if (nav.room != list.room) nav else nav.copy(threadList = list, thread = null)

    /** The request shown when there is no server at all. */
    val FIRST_SERVER = AddServerRequest(0, null)

    /**
     * Whether a screen of [room] is on top of [nav] ([accounts]: the server ids): its account is
     * the one shown, no account screen, new server or page of a share over it, and [room] is the room on screen
     * (with its threads, details and lists over it).
     */
    fun showsRoom(nav: NavState, accounts: List<String>, room: OpenRoom): Boolean {
        val id = selected(nav, accounts) ?: return false
        return id == room.serverId && nav.addServer == null && !nav.diagnostics && nav.accountScreen != id && nav.pick?.shared == null && nav.room == room
    }

    /** The account on screen: the chosen one while it exists, else the start's, else the first. */
    fun selected(nav: NavState, accounts: List<String>): String? =
        nav.selected?.takeIf { it in accounts } ?: nav.atStart?.takeIf { it in accounts } ?: accounts.firstOrNull()

    /**
     * The account a start shows: the one last in use ([last]) while it is not signed out (one being
     * restored counts as signed in), else the first that is not, else, with all of them signed out,
     * the last one while it exists, else the first. [accounts]: the configured ones in order with
     * their phases.
     */
    fun startAccount(last: String?, accounts: List<Pair<String, AccountPhase>>): String? {
        val usable = accounts.filter { it.second !is AccountPhase.SignedOut }.ifEmpty { accounts }
        return (usable.firstOrNull { it.first == last } ?: usable.firstOrNull())?.first
    }

    /** The entry of [selected] among [accounts] ([id] gives an entry's server id). */
    fun <T> selectedEntry(nav: NavState, accounts: List<T>, id: (T) -> String): T? {
        val selected = selected(nav, accounts.map(id)) ?: return null
        return accounts.firstOrNull { id(it) == selected }
    }

    /**
     * The screen for [nav], the configured [accounts] (ids, in order) and the phase of the
     * selected account ([phase], null while its state is not known yet); [Screen.Terms] while
     * [terms] (the terms of use are pending) once the core has started, and before them
     * [Screen.AgeClosed] while the app is closed for [age].
     */
    fun decide(
        start: StartState,
        nav: NavState,
        accounts: List<String>,
        phase: AccountPhase?,
        debug: Boolean,
        terms: Boolean = false,
        age: AgeReason? = null,
    ): Screen {
        when (start) {
            StartState.Starting -> return Screen.Starting
            is StartState.Failed -> return Screen.StartFailed(start.error)
            StartState.Started -> Unit
        }
        if (age != null) return Screen.AgeClosed(age)
        // While the terms are pending ([terms]) nothing else shows, whatever the navigation holds.
        if (terms) return Screen.Terms
        if (nav.diagnostics && debug) return Screen.Diagnostics
        val id = selected(nav, accounts)
            ?: return Screen.AddServer(nav.addServer ?: FIRST_SERVER, cancellable = false)
        // What was shared waits for its room over everything, whatever the workspace under it is.
        nav.pick?.takeIf { it.shared != null && it.serverId in accounts }?.let { return Screen.Pick(it) }
        nav.addServer?.let { return Screen.AddServer(it, cancellable = true) }
        return when (phase) {
            null, AccountPhase.Restoring -> Screen.Restoring(id)
            AccountPhase.WaitingForSecrets -> Screen.WaitingForSecrets(id)
            is AccountPhase.SignedOut -> Screen.Login(id)
            AccountPhase.SignedIn, AccountPhase.Suspended -> when {
                nav.accountScreen == id -> when (id) {
                    nav.notices -> Screen.Notices(id)
                    nav.appSettings -> Screen.AppSettings(id)
                    nav.profile -> Screen.Profile(id)
                    else -> Screen.Account(id)
                }
                nav.room?.serverId == id && nav.media != null && mediaOver(nav, nav.media) -> when (nav.media.kind) {
                    MediaKind.PICTURE -> Screen.Viewer(nav.media)
                    MediaKind.VIDEO -> Screen.Video(nav.media)
                }
                nav.room?.serverId == id && nav.text != null && pageOver(nav, nav.text.room, nav.text.thread) -> Screen.SelectText(nav.text)
                nav.room?.serverId == id && nav.pick != null && pickOver(nav, nav.pick) -> Screen.Pick(nav.pick)
                nav.room?.serverId == id -> nav.thread?.takeIf { it.room == nav.room }
                    ?.let { Screen.Thread(id, it.rid, it.id, it.tmid) }
                    ?: nav.threadList?.takeIf { it.room == nav.room }?.let { Screen.ThreadList(id, it.rid) }
                    ?: nav.search?.takeIf { it.front && it.room == nav.room }?.let { Screen.Search(id, it.rid) }
                    ?: nav.panels?.takeIf { it.front && it.room == nav.room }?.let { Screen.Panel(id, it.rid, it.top, it.about(it.top)) }
                    ?: Screen.Room(id, nav.room.rid)
                nav.opening?.serverId == id -> Screen.Opening(id, nav.opening)
                nav.searchAll == id -> Screen.SearchAll(id)
                nav.directory == id -> Screen.Directory(id)
                nav.create?.serverId == id -> Screen.New(id, nav.create.kind)
                else -> Screen.Home(id)
            }
            is AccountPhase.Failed -> Screen.Failed(id, phase.error)
        }
    }

    /** Whether [a] and [b] show the same screen; the page of a share over one of them does not count: what opens again, opens under it. */
    fun sameScreen(a: NavState, b: NavState): Boolean {
        fun screen(nav: NavState): Screen {
            val under = if (nav.pick?.shared != null) nav.copy(pick = null) else nav
            return decide(StartState.Started, under, listOfNotNull(nav.selected), AccountPhase.SignedIn, debug = false)
        }
        return screen(a) == screen(b)
    }

    /**
     * The state after the system back button, or null when the app has nothing to close (the
     * system then leaves the app). A login in progress is cancelled by the login screen itself
     * ([LoginRules.backCancelsLogin]).
     */
    fun back(nav: NavState, screen: Screen): NavState? = when (screen) {
        Screen.Diagnostics -> nav.copy(diagnostics = false)
        is Screen.AddServer -> if (screen.cancellable) nav.copy(addServer = null) else null
        // Back to the search a hit of it was shown from, to the room it was opened from (a
        // mention, a link), else to the list.
        is Screen.Room -> when {
            nav.search != null && !nav.search.front ->
                nav.copy(search = nav.search.copy(front = true), panels = nav.panels?.copy(front = true))
            nav.panels != null && !nav.panels.front -> nav.copy(panels = nav.panels.copy(front = true))
            else -> pop(nav) ?: nav.copy(room = null, thread = null, threadList = null)
        }
        // The list or the details before it, else the room as it was.
        is Screen.Panel -> nav.copy(panels = nav.panels?.popped())
        // The search closes: its room as it was.
        is Screen.Search -> nav.copy(search = null)
        // What was shared still waits: back to the choice of its room.
        is Screen.Opening -> (screen.opening.under ?: pop(nav) ?: nav.copy(opening = null)).let { n -> screen.opening.pick?.takeIf { it.shared != null }?.let { openShare(n, it) } ?: n }
        is Screen.Directory -> nav.copy(directory = null)
        is Screen.SearchAll -> nav.copy(searchAll = null)
        is Screen.New -> nav.copy(create = null)
        // Back to the thread list or the search it was opened from, or to the room, as it was.
        is Screen.Thread -> nav.copy(thread = null)
        is Screen.ThreadList -> nav.copy(threadList = null, thread = null)
        is Screen.Account -> nav.copy(accountScreen = null, notices = null, appSettings = null, profile = null)
        // Back to the account screen (with unsaved edits the screen asks first: AppCore.backFrom).
        is Screen.Profile -> nav.copy(profile = null)
        // Back to the account screen.
        is Screen.AppSettings -> nav.copy(appSettings = null, notices = null)
        // Back to the app's settings when they are under the notices, else to the account screen.
        is Screen.Notices -> nav.copy(notices = null)
        is Screen.Viewer, is Screen.Video -> nav.copy(media = null)
        is Screen.SelectText -> nav.copy(text = null)
        is Screen.Pick -> nav.copy(pick = null)
        // The account's own screens, the start, the terms and the closed app: back leaves the app, as from a
        // home screen.
        Screen.Starting, is Screen.StartFailed, is Screen.Restoring, is Screen.WaitingForSecrets,
        is Screen.Login, is Screen.Home, is Screen.Failed, Screen.Terms, is Screen.AgeClosed,
        -> null
    }
}

/**
 * Whether leaving [screen] waits for its own question or a save ([AppCore.holdsLeave]): a room's
 * or a thread's changed message edit, a form over a room ([FormModel]), the profile. Each hold shows its
 * question when asked and is true while one is up or a save runs; other screens never hold.
 */
object LeaveRules {
    fun holds(
        screen: Screen,
        room: (OpenRoom) -> Boolean,
        thread: (OpenThread) -> Boolean,
        form: (Screen.Panel) -> Boolean,
        profile: (String) -> Boolean,
    ): Boolean = when {
        screen is Screen.Thread -> thread(screen.key)
        screen is Screen.Room -> room(OpenRoom(screen.serverId, screen.rid))
        screen is Screen.Panel -> form(screen)
        screen is Screen.Profile -> profile(screen.serverId)
        else -> false
    }
}

/** Where the login screen's error line stands: above the button of the form on screen, [TOP] without one. */
enum class LoginErrorAt { TOP, PASSWORD, CODE, BROWSER }

object LoginRules {
    /**
     * What went with the session the server ended ([lost], `LoginScreen.lost`), with its numbers;
     * null when that is nothing. [kept]: drafts of the account still held here, which come back
     * with the same user's sign-in and so are not lost.
     */
    fun lost(lost: LostUnsent?, kept: Int): LocalizedText? {
        val messages = lost?.messages?.toInt() ?: 0
        val drafts = ((lost?.drafts?.toInt() ?: 0) - kept).coerceAtLeast(0)
        val m = text("mobile.login.lost_messages", "count" to messages)
        val d = text("mobile.login.lost_drafts", "count" to drafts)
        return when {
            messages > 0 && drafts > 0 -> text("mobile.login.lost_both", "messages" to m, "drafts" to d)
            messages > 0 -> text("mobile.login.lost", "what" to m)
            drafts > 0 -> text("mobile.login.lost", "what" to d)
            else -> null
        }
    }

    fun errorAt(login: LoginScreen): LoginErrorAt = when {
        login.twoFactor != null -> LoginErrorAt.CODE
        login.browser != null -> LoginErrorAt.BROWSER
        login.options?.form == true -> LoginErrorAt.PASSWORD
        else -> LoginErrorAt.TOP
    }

    /** Whether [error] is the server's refusal of what the form's field [at] held (the password, the code), so that the field has it too. */
    fun refusesField(at: LoginErrorAt, error: LocalizedText?): Boolean = when (at) {
        LoginErrorAt.PASSWORD -> error?.key == "errors.unauthorized"
        LoginErrorAt.CODE -> error?.key == "errors.two_factor_invalid"
        LoginErrorAt.TOP, LoginErrorAt.BROWSER -> false
    }

    /**
     * Whether the e-mailed code is dead after a try that was answered with [answer] (null: signed in),
     * [spent] before it: too many wrong tries end it, and the next one makes the server mail another.
     */
    fun codeSpent(spent: Boolean, answer: ErrorKind?): Boolean = when (answer) {
        null, ErrorKind.TwoFactorInvalid -> false
        is ErrorKind.Unauthorized -> spent || answer.rejection == AuthRejection.TWO_FACTOR_ATTEMPTS_EXCEEDED
        else -> spent
    }

    /** Whether the code's time line is said by itself: when the time is up, not while it is ahead. */
    fun saysExpiry(line: LocalizedText): Boolean = line.key == "mobile.login.tfa_expired"

    /** The autofill hint of the code's field: a one-time code, never a password. */
    fun codeHint(method: TwoFactorMethod): String =
        CredentialRules.autofillHint(if (method == TwoFactorMethod.EMAIL) InputKind.EMAIL_CODE else InputKind.APP_CODE)

    /** Back on the login screen ends a two-factor round or a pending browser login. */
    fun backCancelsLogin(login: LoginScreen?): Boolean =
        login != null && (login.twoFactor != null || login.browser != null)

    /** The form and its buttons are locked while a request runs or the app awaits a call. */
    fun locked(login: LoginScreen, callInFlight: Boolean): Boolean = login.busy || callInFlight

    /**
     * Whether the code field takes digits only: an e-mailed code is digits (the server takes it
     * without the dash), a TOTP prompt also takes the backup codes, which have letters.
     */
    fun numericCode(method: TwoFactorMethod): Boolean = method == TwoFactorMethod.EMAIL
}

object RestoreRules {
    const val LOGOUT_AFTER_MS = 3_000L

    /**
     * Whether the restoring screen offers "Sign out". A sign-out while restoring revokes nothing
     * (the token is not known yet), and a restore normally takes milliseconds: the way out is
     * offered only once the restore has been on screen for [LOGOUT_AFTER_MS].
     */
    fun offerLogout(elapsedMs: Long): Boolean = elapsedMs >= LOGOUT_AFTER_MS
}

/**
 * Times the accept button of an account confirmation: it works only after the dialog for that
 * confirmation has been on screen, with the app in front, for [delayMs] without a break. A
 * new confirmation (another id) or the dialog leaving the screen starts the wait again, so a
 * tap meant for something else, or made before the user could read whom they would sign in
 * as, cannot accept it.
 */
class ConfirmGate(private val delayMs: Long = DEFAULT_DELAY_MS) {
    private var id: ULong? = null
    private var since: Long? = null

    /** The dialog for confirmation [confirmationId] is visible from [nowMs] on. */
    fun shown(confirmationId: ULong, nowMs: Long) {
        if (id != confirmationId || since == null) {
            id = confirmationId
            since = nowMs
        }
    }

    /** The dialog left the screen (the app went to the background, the dialog closed). */
    fun hidden() {
        since = null
    }

    /**
     * A touch during the wait starts it again: a person who goes on tapping where another button
     * was never wakes the one that now stands there. After the wait it changes nothing.
     */
    fun touched(nowMs: Long) {
        val start = since ?: return
        if (nowMs - start < delayMs) since = nowMs
    }

    fun acceptEnabled(confirmationId: ULong, nowMs: Long): Boolean {
        val start = since ?: return false
        return id == confirmationId && nowMs - start >= delayMs
    }

    /** The accept button works: the wait is over and no answer of ours is in flight. */
    fun acceptButtonEnabled(confirmationId: ULong, nowMs: Long, answering: Boolean): Boolean =
        !answering && acceptEnabled(confirmationId, nowMs)

    /**
     * Whether a tap answers: never while an answer is in flight; a refusal at any time, an
     * acceptance only once the wait is over (checked at the tap, not at the last drawing).
     */
    fun takesAnswer(accept: Boolean, confirmationId: ULong, nowMs: Long, answering: Boolean): Boolean =
        !answering && (!accept || acceptEnabled(confirmationId, nowMs))

    /** Milliseconds until [acceptEnabled] turns true while the dialog stays; 0 when it is. */
    fun msUntilEnabled(confirmationId: ULong, nowMs: Long): Long {
        val start = since ?: return delayMs
        if (id != confirmationId) return delayMs
        return (delayMs - (nowMs - start)).coerceAtLeast(0)
    }

    companion object {
        const val DEFAULT_DELAY_MS = 1_000L
    }
}
