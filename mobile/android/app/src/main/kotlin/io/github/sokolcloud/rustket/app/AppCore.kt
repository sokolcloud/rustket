package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.AccountFlows
import io.github.sokolcloud.rustket.ffi.Account
import io.github.sokolcloud.rustket.ffi.AccountInfo
import io.github.sokolcloud.rustket.ffi.AccountNotice
import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.AccountSnapshot
import io.github.sokolcloud.rustket.ffi.Connection
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.LoginService
import io.github.sokolcloud.rustket.ffi.RoomListPrefs
import io.github.sokolcloud.rustket.ffi.RoomRow
import io.github.sokolcloud.rustket.ffi.Rustket
import io.github.sokolcloud.rustket.ffi.ServerCandidate
import io.github.sokolcloud.rustket.ffi.SyncStatus
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.CoroutineExceptionHandler
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.conflate
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.emitAll
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.receiveAsFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import java.time.ZoneId

/** A snapshot and when it arrived ([AppCore.clock]), for the countdowns that count from then. */
class TimedSnapshot(val snapshot: AccountSnapshot, val receivedAtMs: Long)

/**
 * The browser login this app started and that the account's state still shows. Holds the URL
 * to open it again; never printed ([toString] leaves it out), logged or saved.
 */
class BrowserPending(
    val url: String,
    val service: String?,
    /** The service's `offer_browser_continue`: show "Continue from browser" while pending. */
    val offerContinue: Boolean,
    /** The account's revision once `begin_browser_login` returned (its state shows the login). */
    val sinceRevision: ULong,
) {
    override fun toString(): String = "BrowserPending(service=$service, offerContinue=$offerContinue)"
}

/** A browser-login URL to open, with the account whose login it is. */
class BrowserOpen(val serverId: String, val url: String) {
    override fun toString(): String = "BrowserOpen(serverId=$serverId)"
}

/** One configured server: its handle, its flows (one per account, for the life of the app). */
class AccountEntry internal constructor(
    info: AccountInfo,
    internal val account: Account,
    internal val flows: AccountFlows,
    now: Long,
) {
    val serverId: String = info.serverId

    /** The server as configured and its version; read again with each state (the facade sets the version before it). */
    internal val infoFlow = MutableStateFlow(info)
    val info: AccountInfo get() = infoFlow.value

    internal val timedFlow = MutableStateFlow(TimedSnapshot(flows.state.value, now))
    internal val errorFlow = MutableStateFlow<LocalizedText?>(null)
    internal val inFlightFlow = MutableStateFlow(0)
    internal val browserFlow = MutableStateFlow<BrowserPending?>(null)
    internal val signingOutFlow = MutableStateFlow(false)
    internal val resendingFlow = MutableStateFlow(false)
    internal val foldedFlow = MutableStateFlow<Set<String>>(emptySet())

    /** The sections folded during the open search (starts empty with each search). */
    internal val searchFoldedFlow = MutableStateFlow<Set<String>>(emptySet())

    /** The folded sections of each user who signed in here. */
    internal val foldMemory = FoldMemory()
    internal val searchFlow = MutableStateFlow<SearchState?>(null)

    /** The open search's field took the focus once (the keyboard comes up when it opens, not again). */
    internal var searchFocusTaken = false
    internal val viewFlow = MutableStateFlow(RoomListView.EMPTY)
    internal val openRowFlow = MutableStateFlow<RoomRow?>(null)
    internal lateinit var filter: FilterSender
    internal val jobs = mutableListOf<Job>()

    /** Whether the last login this app started here was a browser login (for its timeout). */
    @Volatile
    internal var lastLoginInBrowser = false

    /** The latest state with its arrival time. */
    val timed: StateFlow<TimedSnapshot> = timedFlow.asStateFlow()

    /** The error of this account's last login call, for its login screen. */
    val error: StateFlow<LocalizedText?> = errorFlow.asStateFlow()

    /** Login calls that have not answered yet (the form stays locked meanwhile). */
    val inFlight: StateFlow<Int> = inFlightFlow.asStateFlow()

    val browser: StateFlow<BrowserPending?> = browserFlow.asStateFlow()

    /** A `logout` of ours has not answered yet. */
    val signingOut: StateFlow<Boolean> = signingOutFlow.asStateFlow()

    /** A `resend_email_code` of ours has not answered yet. */
    val resending: StateFlow<Boolean> = resendingFlow.asStateFlow()

    /**
     * The ids of the sections folded in this account's list (for the life of the process, per
     * user signed in here).
     */
    val folded: StateFlow<Set<String>> = foldedFlow.asStateFlow()

    /** The room search; null while closed. */
    val search: StateFlow<SearchState?> = searchFlow.asStateFlow()

    /** The room list as the screen draws it, computed off the main thread. */
    val view: StateFlow<RoomListView> = viewFlow.asStateFlow()

    /** The row of the room opened from the list (its screen keeps it while the list is filtered). */
    val openRow: StateFlow<RoomRow?> = openRowFlow.asStateFlow()

    /** The server's name, or its address when it has none. */
    val label: String get() = info.name.ifBlank { info.url }
}

/** Where the app's avatar cache hears about sign-outs and changed avatars. */
interface AvatarEvents {
    fun dropAccount(serverId: String)

    fun changed(serverId: String, username: String?, userId: String?, rid: String?)

    /** The account signed in or came back online: what failed meanwhile may be asked again. */
    fun retry(serverId: String)

    companion object {
        val NONE = object : AvatarEvents {
            override fun dropAccount(serverId: String) = Unit

            override fun changed(serverId: String, username: String?, userId: String?, rid: String?) = Unit

            override fun retry(serverId: String) = Unit
        }
    }
}

/** Something to tell the user once (a snackbar). */
data class UserMessage(val id: Long, val text: LocalizedText)

/**
 * The app's one core object, owned by the Application: the `Rustket`, its start and the
 * lifecycle calls ([lifecycle]), the accounts with one [AccountFlows] each, the navigation
 * state, link handling and every call the screens make. Calls into the core run on [scope]
 * (a background dispatcher), never on the main thread; screens collect the flows.
 */
class AppCore(
    private val rustket: Rustket,
    val debug: Boolean,
    val clock: () -> Long,
    private val log: (String) -> Unit,
    private val avatarEvents: AvatarEvents = AvatarEvents.NONE,
    /** The pause in typing after which a search is sent. */
    private val searchPauseMs: Long = SEARCH_PAUSE_MS,
    /** `BuildConfig.VERSION_NAME` and `GIT_REVISION`, for the account screen's [BuildLine]. */
    val versionName: String = "",
    val revision: String = "",
) {
    private val scope = CoroutineScope(
        SupervisorJob() + Dispatchers.Default + CoroutineExceptionHandler { _, e ->
            // Only the class: a message could quote what the user typed.
            log("unexpected ${e.javaClass.name}")
        },
    )
    private val accountsLock = Mutex()
    private val accountsFlow = MutableStateFlow<List<AccountEntry>>(emptyList())
    private val navFlow = MutableStateFlow(NavState())
    private val messagesFlow = MutableStateFlow<List<UserMessage>>(emptyList())
    private val warningFlow = MutableStateFlow<LinkRoute.Warning?>(null)
    private val roomRequestFlow = MutableStateFlow<RoomRequest?>(null)
    // A URL taken by a collector that is cancelled before it could use it (the activity left
    // RESUMED at that moment) goes back into the channel, for the next collector.
    private val browserOpenChannel: Channel<BrowserOpen> =
        Channel(Channel.BUFFERED, onUndeliveredElement = { requeueBrowserOpen(it) })
    private val prefsFlow = MutableStateFlow<RoomListPrefs?>(null)
    private val prefsWrites = Channel<RoomListPrefs>(Channel.CONFLATED)
    private val readRuleFlow = MutableStateFlow<Boolean?>(null)
    private val readRuleWrites = Channel<Boolean>(Channel.CONFLATED)
    private val sessionFlow = MutableStateFlow<RoomSession?>(null)
    private val threadSessionFlow = MutableStateFlow<RoomSession?>(null)
    private val composers = HashMap<OpenRoom, Composer>()
    private val threadComposers = HashMap<OpenThread, Composer>()
    /** What the next thread session of [NavState.thread] does first ([openThread]). */
    @Volatile private var threadFocus: Pair<OpenThread, ThreadFocus>? = null
    private val threadListSessionFlow = MutableStateFlow<ThreadListSession?>(null)
    /** What the next thread list session of [NavState.threadList] shows first ([openThreadList], [restoreNav]). */
    @Volatile private var listStart: Pair<OpenThreadList, ThreadQuery>? = null
    private val draftOwners = DraftOwners()
    private val ids = AtomicLong(1)

    /** Links handed to [handleLink] (for the instrumented tests). */
    internal val linksTaken = AtomicInteger()

    val lifecycle = LifecycleDriver(
        core = object : CoreLifecycle {
            override suspend fun start() {
                rustket.start()
                refreshAccounts()
                prefsFlow.value = rustket.roomListPrefs()
                readRuleFlow.value = rustket.markReadOnOpen()
            }

            override suspend fun suspendAll() {
                rustket.suspend()
            }

            override fun resumeAll() {
                rustket.resume()
            }

            override suspend fun secretsStatus() {
                rustket.secretsStatus()
            }
        },
        scope = scope,
        describe = { e ->
            val error = if (e is FfiException) ErrorText.of(e) else text("app.error")
            text("mobile.app.start_failed", "error" to error)
        },
        log = log,
    )

    val accounts: StateFlow<List<AccountEntry>> = accountsFlow.asStateFlow()
    val nav: StateFlow<NavState> = navFlow.asStateFlow()
    val messages: StateFlow<List<UserMessage>> = messagesFlow.asStateFlow()
    val warning: StateFlow<LinkRoute.Warning?> = warningFlow.asStateFlow()

    /** A room a link asked for, until it is opened or found missing. */
    val roomRequest: StateFlow<RoomRequest?> = roomRequestFlow.asStateFlow()

    /**
     * The open room of the room screen ([NavState.room]): one session per room screen, opened
     * when the screen asks for a room and ended when it leaves it for good.
     */
    val session: StateFlow<RoomSession?> = sessionFlow.asStateFlow()

    /** The open thread of the thread screen ([NavState.thread]), over the room's [session]. */
    val threadSession: StateFlow<RoomSession?> = threadSessionFlow.asStateFlow()

    /**
     * The room's thread list ([NavState.threadList]), over the room's [session]: it stays while
     * a thread opened from it covers it, and ends when the list is left for good.
     */
    val threadListSession: StateFlow<ThreadListSession?> = threadListSessionFlow.asStateFlow()

    /** How every account's room list is shown (shared); null until the core has started. */
    val prefs: StateFlow<RoomListPrefs?> = prefsFlow.asStateFlow()

    /**
     * The rule for marking rooms read, shared by every account and the desktop
     * (`mark_read_on_open`): true marks a room when it is on screen, false once its first
     * unread message was on screen. Null until the core has started.
     */
    val markReadOnOpen: StateFlow<Boolean?> = readRuleFlow.asStateFlow()

    /**
     * Browser-login URLs to open; the activity takes each once, while it is started, and opens
     * it only if [stillOpens] (it may have waited while the app was in the background).
     */
    val browserOpens: Flow<BrowserOpen> = browserOpenChannel.receiveAsFlow()

    fun launch() {
        lifecycle.launch()
        scope.launch { roomRequestFlow.collectLatest { it?.let { request -> resolve(request) } } }
        scope.launch { navFlow.map { it.room }.distinctUntilChanged().collect(::switchRoom) }
        scope.launch { navFlow.map { ScreenRules.thread(it) }.distinctUntilChanged().collect(::switchThread) }
        scope.launch { navFlow.map { ScreenRules.threadList(it) }.distinctUntilChanged().collect(::switchThreadList) }
        scope.launch {
            // One writer, in order; a burst of changes writes the last.
            for (prefs in prefsWrites) rustket.setRoomListPrefs(prefs)
        }
        scope.launch {
            for (on in readRuleWrites) rustket.setMarkReadOnOpen(on)
        }
    }

    /** From the connectivity callback (not the main thread); the core returns at once. */
    fun networkChanged(online: Boolean) = rustket.networkChanged(online)

    /** Whether [open] is still the browser login its account waits for. */
    fun stillOpens(open: BrowserOpen): Boolean {
        val entry = entry(open.serverId) ?: return false
        val snapshot = entry.timed.value.snapshot
        return BrowserRules.stillOpens(entry.browser.value, open.url, snapshot.revision, snapshot.login?.browser)
    }

    /** Whether [entry] has a browser login of ours that its state at hand does not say ended. */
    private fun browserPending(entry: AccountEntry): Boolean {
        val pending = entry.browser.value ?: return false
        val snapshot = entry.timed.value.snapshot
        return BrowserRules.stillPending(pending, snapshot.revision, snapshot.login?.browser)
    }

    // Navigation

    fun select(serverId: String) {
        updateNav {
            it.copy(
                selected = serverId,
                addServer = null,
                diagnostics = false,
                thread = it.thread?.takeIf { t -> t.serverId == serverId },
                threadList = it.threadList?.takeIf { l -> l.serverId == serverId },
            )
        }
        // A room a link asked for in another workspace is no longer wanted.
        roomRequestFlow.update { it?.takeIf { request -> request.serverId == serverId } }
    }

    /**
     * The activity's saved navigation after the process was killed in the background: applied
     * once, only while nothing has changed the navigation since the start.
     */
    fun restoreNav(saved: SavedNav) = updateNav {
        if (it != NavState()) return@updateNav it
        val restored = saved.applyTo(it)
        // The list's filter and search text come back with it.
        restored.threadList?.let { list -> listStart = list to (saved.listQuery ?: ThreadQuery()) }
        restored
    }

    /** Every change of the navigation: a thread stays only over its own room ([ScreenRules.normal]). */
    private fun updateNav(change: (NavState) -> NavState) = navFlow.update { ScreenRules.normal(change(it)) }

    // The room list

    /** Opens the room of [row] (tapped in the list of [serverId]). */
    fun openRoom(serverId: String, row: RoomRow) {
        val entry = entry(serverId) ?: return
        entry.openRowFlow.value = row
        roomRequestFlow.value = null
        updateNav { it.copy(selected = serverId, room = OpenRoom(serverId, row.rid), accountScreen = null, thread = null, threadList = null) }
    }

    /** Opens the thread [tmid] of [room] by its message [id] (the parent or a reply), over the room's screen. */
    fun openThread(room: OpenRoom, id: String, focus: ThreadFocus = ThreadFocus.None, tmid: String = id) {
        val t = OpenThread(room.serverId, room.rid, id, tmid)
        threadFocus = t to focus
        updateNav { ScreenRules.openThread(it, t, fromList = false) }
    }

    /** Opens thread [id] (a row of [list]) over the list: back returns to the list. */
    fun openThreadFromList(list: OpenThreadList, id: String) {
        val t = OpenThread(list.serverId, list.rid, id, id)
        threadFocus = t to ThreadFocus.None
        updateNav { ScreenRules.openThread(it, t, fromList = true) }
    }

    /** Opens the thread list of [room] over its screen, showing [query] first. */
    fun openThreadList(room: OpenRoom, query: ThreadQuery) {
        val list = OpenThreadList(room.serverId, room.rid)
        listStart = list to query
        updateNav { ScreenRules.openThreadList(it, list) }
    }

    /** What the open thread list shows (its filter and search text), for the activity's saved state. */
    fun threadListQuery(): ThreadQuery? {
        val list = ScreenRules.threadList(navFlow.value) ?: return null
        return threadListSessionFlow.value?.takeIf { it.key == list }?.state?.value?.query
    }

    // The open room

    /** Ends the session of the room left, starts one for [room]. */
    private fun switchRoom(room: OpenRoom?) {
        val old = sessionFlow.value
        if (old?.key == room) return
        sessionFlow.value = null
        old?.close()
        if (room == null) return
        // The session's own work ends with it; an error in it is reported as the app's are.
        val sessionScope = CoroutineScope(scope.coroutineContext + SupervisorJob(scope.coroutineContext[Job]))
        val session = RoomSession(
            key = room,
            scope = sessionScope,
            appScope = scope,
            open = { observer -> FfiRoomHandle(roomAccount(room).openRoom(room.rid, observer)) },
            zone = ZoneId::systemDefault,
            post = ::post,
            log = log,
            composer = composer(room),
            me = { entry(room.serverId)?.let { it.timedFlow.value.snapshot.me?.username ?: it.info.username } },
            onOpenThread = { id, tmid, focus -> openThread(room, id, focus, tmid) },
            clock = clock,
            online = online(room.serverId),
        )
        sessionFlow.value = session
        session.start { roomReady(room) }
        sessionScope.launch {
            val closed = session.phase.first { it is RoomPhase.Closed } as RoomPhase.Closed
            // The facade ended it (deleted, left, signed out) or it could not be opened.
            if (navFlow.value.room == room) {
                post(closed.why)
                updateNav { it.copy(room = it.room?.takeIf { r -> r != room }) }
            }
        }
    }

    /** Ends the session of the thread left, starts one for [thread]. */
    private fun switchThread(thread: OpenThread?) {
        val old = threadSessionFlow.value
        if (old?.thread == thread) return
        threadSessionFlow.value = null
        old?.close()
        if (thread == null) return
        val room = thread.room
        val focus = threadFocus?.takeIf { it.first == thread }?.second ?: ThreadFocus.None
        threadFocus = null
        val sessionScope = CoroutineScope(scope.coroutineContext + SupervisorJob(scope.coroutineContext[Job]))
        val session = RoomSession(
            key = room,
            thread = thread,
            scope = sessionScope,
            appScope = scope,
            open = { observer -> FfiRoomHandle(roomAccount(room).openThread(room.rid, thread.id, observer)) },
            zone = ZoneId::systemDefault,
            post = ::post,
            log = log,
            composer = threadComposer(thread),
            me = { entry(room.serverId)?.let { it.timedFlow.value.snapshot.me?.username ?: it.info.username } },
            focus = focus,
            clock = clock,
            online = online(room.serverId),
        )
        threadSessionFlow.value = session
        session.start { roomReady(room) }
        sessionScope.launch {
            val closed = session.phase.first { it is RoomPhase.Closed } as RoomPhase.Closed
            // The facade ended it (the thread or its room gone, signed out) or it could not be
            // opened. A room that ends ends its thread too: the room's watcher says that, once.
            if (ScreenRules.thread(navFlow.value) == thread) {
                if (!ThreadRules.roomEnds(closed.why)) post(closed.why)
                updateNav { it.copy(thread = it.thread?.takeIf { t -> t != thread }) }
            }
        }
    }

    /** Ends the session of the thread list left, starts one for [list]. */
    private fun switchThreadList(list: OpenThreadList?) {
        val old = threadListSessionFlow.value
        if (old?.key == list) return
        threadListSessionFlow.value = null
        old?.close()
        if (list == null) return
        val start = listStart?.takeIf { it.first == list }?.second ?: ThreadQuery()
        listStart = null
        val room = list.room
        val sessionScope = CoroutineScope(scope.coroutineContext + SupervisorJob(scope.coroutineContext[Job]))
        val session = ThreadListSession(
            key = list,
            scope = sessionScope,
            // The room's own session holds the handle the list is asked of.
            room = { sessionFlow.first { it?.key == room }!!.listOpener() },
            post = ::post,
            log = log,
            start = start,
        )
        threadListSessionFlow.value = session
        session.start()
        sessionScope.launch {
            val why = session.closedWhy.first { it != null }!!
            // The facade ended it (the room gone, signed out): the screen leaves. A room that
            // ends ends its list too: the room's watcher says that, once.
            if (ScreenRules.threadList(navFlow.value) == list) {
                if (!ThreadRules.roomEnds(why)) post(why)
                updateNav { it.copy(threadList = it.threadList?.takeIf { l -> l != list }) }
            }
        }
    }

    /**
     * The composer of [thread], while the process lives: one per thread, however it was opened
     * (by its parent or a reply). The activity saves its draft, quotes and edit as a room's.
     */
    internal fun threadComposer(thread: OpenThread): Composer =
        synchronized(composers) { threadComposers.getOrPut(composerKey(thread)) { Composer() } }

    private fun threadComposerOrNull(thread: OpenThread): Composer? = synchronized(composers) { threadComposers[composerKey(thread)] }

    /** A thread's composer goes by the thread, not by the message it was opened by. */
    private fun composerKey(thread: OpenThread) = OpenThread(thread.serverId, thread.rid, thread.tmid, thread.tmid)

    /** The unsent text of [thread], for the activity's saved state ([draft] for a thread). */
    fun threadDraft(thread: OpenThread): String? = threadComposerOrNull(thread)?.state?.value?.draftText?.takeIf { it.isNotEmpty() }

    /** The messages the draft of [thread] quotes. */
    fun threadQuotes(thread: OpenThread): List<QuoteDraft> = threadComposerOrNull(thread)?.state?.value?.draftQuotes.orEmpty()

    /** The reply being edited in [thread], for the activity's saved state. */
    fun threadEdit(thread: OpenThread): SavedEdit? = threadComposerOrNull(thread)?.savedEdit()

    /** Puts a thread's saved draft, quotes and edit back after the process was killed (the edit last: they go aside). */
    fun restoreThread(thread: OpenThread, draft: String?, quotes: List<QuoteDraft>, edit: SavedEdit?) {
        val c = threadComposer(thread)
        draft?.let(c::restore)
        c.restoreQuotes(quotes)
        edit?.let(c::restoreEdit)
    }

    /** Whether the account of [serverId] is connected and its sync idle, as it changes (once the account is there). */
    private fun online(serverId: String): Flow<AccountLink> = flow {
        val entry = accountsFlow.map { list -> list.firstOrNull { it.serverId == serverId } }.first { it != null } ?: return@flow
        emitAll(entry.flows.state.map { AccountLink(it.connection is Connection.Online, it.sync is SyncStatus.Idle) })
    }

    private fun roomAccount(room: OpenRoom): Account = entry(room.serverId)?.account ?: throw FfiException.UnknownServer()

    /**
     * Waits until [room] can be opened: its account exists and its list knows the room (after a
     * restart the list loads first); false when the list says it is gone (the screen leaves).
     */
    private suspend fun roomReady(room: OpenRoom): Boolean {
        val entry = accountsFlow.map { list -> list.firstOrNull { it.serverId == room.serverId } }.first { it != null }
            ?: return false
        val state = combine(entry.viewFlow, entry.openRowFlow) { view, row ->
            RoomScreenRules.state(room.rid, view, row)
        }.first { it != RoomScreenState.Waiting }
        return state is RoomScreenState.Shown
    }

    /**
     * The composer of [room]: what was typed there, while the process lives; dropped when the
     * user signs out here, the server is removed, or another user signs in there.
     */
    fun composer(room: OpenRoom): Composer = synchronized(composers) { composers.getOrPut(room) { Composer() } }

    /** The unsent text of [room], for the activity's saved state; null when there is none (never a text being edited). */
    fun draft(room: OpenRoom): String? =
        synchronized(composers) { composers[room] }?.state?.value?.draftText?.takeIf { it.isNotEmpty() }

    /** Puts a saved draft back after the process was killed. */
    fun restoreDraft(room: OpenRoom, text: String) = composer(room).restore(text)

    /** The messages the draft of [room] quotes, while the process lives. */
    fun quotes(room: OpenRoom): List<QuoteDraft> =
        synchronized(composers) { composers[room] }?.state?.value?.draftQuotes.orEmpty()

    /** Puts saved quotes back after the process was killed. */
    fun restoreQuotes(room: OpenRoom, quotes: List<QuoteDraft>) = composer(room).restoreQuotes(quotes)

    /** The message being edited in [room], for the activity's saved state. */
    fun edit(room: OpenRoom): SavedEdit? = synchronized(composers) { composers[room] }?.savedEdit()

    /** Puts a saved edit back after the process was killed (after its draft and quotes). */
    fun restoreEdit(room: OpenRoom, edit: SavedEdit) = composer(room).restoreEdit(edit)

    /**
     * Back from [screen] (the system's back, the top bar's arrow): leaving a room with a changed
     * edit first asks ([MessageActions.leaving]); otherwise as [back].
     */
    fun backFrom(screen: Screen) {
        if (screen is Screen.Thread) {
            val s = threadSessionFlow.value?.takeIf { it.thread == screen.key }
            if (s != null && s.actions.holdLeave()) return
        }
        if (screen is Screen.Room) {
            val s = sessionFlow.value?.takeIf { it.key == OpenRoom(screen.serverId, screen.rid) }
            if (s != null && s.actions.holdLeave()) return
        }
        back(screen)
    }

    private fun dropDrafts(serverId: String) = synchronized(composers) {
        draftOwners.forget(serverId)
        composers.keys.removeAll { it.serverId == serverId }
        threadComposers.keys.removeAll { it.serverId == serverId }
    }

    /** [userId] is signed in at [serverId]: another user's drafts there go. */
    private fun draftsOf(serverId: String, userId: String) = synchronized(composers) {
        if (draftOwners.signedIn(serverId, userId)) {
            composers.keys.removeAll { it.serverId == serverId }
            threadComposers.keys.removeAll { it.serverId == serverId }
        }
    }

    fun openAccountScreen(serverId: String) {
        dropRoomRequest()
        updateNav { it.copy(selected = serverId, accountScreen = serverId, notices = null) }
    }

    /** The third-party notices, over the account screen of [serverId] (open: [openAccountScreen]). */
    fun openNotices(serverId: String) = updateNav { it.copy(notices = serverId) }

    /**
     * Folds or unfolds a section of the list on screen: a search's list only for that search (a
     * list folded before the search shows its matches), otherwise the account's list (also while
     * an open search's field is empty: that is the list shown then).
     */
    fun toggleSection(serverId: String, sectionId: String) {
        val entry = entry(serverId) ?: return
        val searching = RoomListView.searchFolds(entry.viewFlow.value.filter)
        val set = if (searching) entry.searchFoldedFlow else entry.foldedFlow
        set.update { if (sectionId in it) it - sectionId else it + sectionId }
    }

    fun openSearch(serverId: String) {
        val entry = entry(serverId) ?: return
        if (entry.searchFlow.value == null) {
            entry.searchFoldedFlow.value = emptySet()
            entry.searchFocusTaken = false
        }
        entry.searchFlow.update { it ?: SearchState("") }
    }

    /**
     * Whether the search field of [serverId] should take the focus now: once per opened search,
     * not again after a rotation or a room visited from it. Main thread.
     */
    fun takeSearchFocus(serverId: String): Boolean {
        val entry = entry(serverId) ?: return false
        if (entry.searchFlow.value == null || entry.searchFocusTaken) return false
        entry.searchFocusTaken = true
        return true
    }

    /** The search field of [serverId] holds [query]; it is sent once typing pauses. */
    fun typeSearch(serverId: String, query: String) {
        val entry = entry(serverId) ?: return
        if (entry.searchFlow.value == null) return
        entry.searchFlow.value = SearchState(query)
        entry.filter.typed(query.trim())
    }

    /** Closes the search of [entry] and clears its filter at once. */
    fun closeSearch(serverId: String) {
        val entry = entry(serverId) ?: return
        closeSearch(entry)
    }

    private fun closeSearch(entry: AccountEntry) {
        entry.searchFlow.value = null
        entry.searchFoldedFlow.value = emptySet()
        entry.filter.now("")
    }

    /** Shows [prefs] in every account's list (`set_room_list_prefs`, off the main thread). */
    fun setPrefs(prefs: RoomListPrefs) {
        prefsFlow.value = prefs
        prefsWrites.trySend(prefs)
    }

    /** Sets the rule for marking rooms read ([markReadOnOpen]): every account and open room follow it at once. */
    fun setMarkReadOnOpen(on: Boolean) {
        readRuleFlow.value = on
        readRuleWrites.trySend(on)
    }

    /** Downloads an image of [serverId] through its account (credentials stay in Rust). */
    suspend fun fetchAsset(serverId: String, url: String): Fetched {
        val entry = entry(serverId) ?: throw AccountGone()
        val asset = entry.account.fetchAsset(url)
        return Fetched(asset.bytes, asset.contentType)
    }

    /** The account of an image is gone (removed). */
    class AccountGone : Exception()

    /** Waits until [request] can be decided against its account's list, then carries it out. */
    private suspend fun resolve(request: RoomRequest) {
        val entry = accountsFlow.map { list -> list.firstOrNull { it.serverId == request.serverId } }.first { it != null }
            ?: return
        val signedIn = entry.timedFlow.map { timed ->
            val phase = timed.snapshot.phase
            phase == AccountPhase.SignedIn || phase == AccountPhase.Suspended
        }
        val decision = RoomRequestResolver.await(request, entry.viewFlow, signedIn)
        // The request may have been replaced while this waited.
        if (!roomRequestFlow.compareAndSet(request, null)) return
        when (val d = decision.first) {
            is RoomRequestDecision.Open -> {
                entry.openRowFlow.value = decision.second.row(d.rid)
                updateNav {
                    it.copy(
                        selected = request.serverId,
                        room = OpenRoom(request.serverId, d.rid),
                        accountScreen = null,
                        thread = null,
                        threadList = null,
                        addServer = null,
                        diagnostics = false,
                    )
                }
            }
            RoomRequestDecision.NotFound -> post(text("mobile.link.room_not_found"))
            RoomRequestDecision.Wait -> Unit
        }
    }

    fun openAddServer(prefill: String? = null, fromLink: Boolean = false) {
        if (!fromLink) dropRoomRequest()
        updateNav {
            it.copy(addServer = AddServerRequest(ids.getAndIncrement(), prefill, fromLink), diagnostics = false)
        }
    }

    /**
     * The user went elsewhere while a link's room waited for its list: the link no longer takes
     * over the screen when the list arrives.
     */
    private fun dropRoomRequest() {
        roomRequestFlow.value = null
    }

    fun closeAddServer() = updateNav { it.copy(addServer = null) }

    /** The system back button on [screen]; false when the app has nothing to close. */
    fun back(screen: Screen) = updateNav { ScreenRules.back(it, screen) ?: it }

    fun showDiagnostics(show: Boolean) {
        if (show) dropRoomRequest()
        updateNav { it.copy(diagnostics = show && debug) }
    }

    fun post(text: LocalizedText) = messagesFlow.update { it + UserMessage(ids.getAndIncrement(), text) }

    fun consumeMessage(id: Long) = messagesFlow.update { list -> list.filterNot { it.id == id } }

    fun dismissWarning() {
        warningFlow.value = null
    }

    // Links

    /** Hands a `rocketchat://` link to the core once it has started; the link is never logged. */
    fun handleLink(url: String) {
        linksTaken.incrementAndGet()
        scope.launch {
            lifecycle.state.first { it == StartState.Started }
            val route = try {
                LinkRouter.route(rustket.handleUrl(url)) { id -> entry(id)?.info?.url ?: id }
            } catch (e: FfiException) {
                log("link failed: ${e.javaClass.simpleName}")
                // The error does not name the account: the browser logins of ours still
                // pending are the candidates.
                val pending = accountsFlow.value.filter(::browserPending).map { it.serverId }
                LinkRouter.failed(ErrorText.info(e), pending)
            }
            apply(route)
        }
    }

    private fun apply(route: LinkRoute) {
        route.warning?.let {
            warningFlow.value = it
            return
        }
        route.select?.let(::select)
        route.addServer?.let { openAddServer(it, fromLink = true) }
        route.room?.let { request ->
            // Resolved against the whole list: a search left open would hide the room.
            entry(request.serverId)?.let(::closeSearch)
            roomRequestFlow.value = request
        }
        route.cancelLogin?.let(::cancelLogin)
        route.message?.let(::post)
    }

    // Servers

    suspend fun probe(url: String): ServerCandidate {
        lifecycle.state.first { it == StartState.Started }
        return rustket.probeServer(url)
    }

    /** Adds the probed server and shows its login; throws the facade's error. */
    suspend fun addServer(candidate: ServerCandidate) {
        val account = rustket.addServer(candidate)
        // Added: entering and selecting it finish even if the caller leaves meanwhile.
        withContext(NonCancellable) {
            val id = account.serverId()
            refreshAccounts(mapOf(id to account))
            select(id)
        }
    }

    fun removeServer(serverId: String) {
        scope.launch {
            try {
                rustket.removeServer(serverId)
            } catch (e: FfiException) {
                post(ErrorText.of(e))
            }
            refreshAccounts()
        }
    }

    fun entry(serverId: String): AccountEntry? = accountsFlow.value.firstOrNull { it.serverId == serverId }

    /** Makes [accounts] match `Rustket.accounts()`: new ones get their flows, removed ones end. */
    private suspend fun refreshAccounts(opened: Map<String, Account> = emptyMap()) = accountsLock.withLock {
        val infos = rustket.accounts()
        val current = accountsFlow.value.associateBy { it.serverId }
        val next = infos.mapNotNull { info ->
            current[info.serverId] ?: open(info, opened[info.serverId])
        }
        val gone = current.values.filter { old -> next.none { it === old } }
        accountsFlow.value = next
        gone.forEach(::closeEntry)
        opened.forEach { (id, account) -> if (next.none { it.serverId == id && it.account === account }) account.close() }
    }

    private fun open(info: AccountInfo, opened: Account?): AccountEntry? {
        val account = opened ?: try {
            rustket.account(info.serverId)
        } catch (e: FfiException) {
            log("account ${info.serverId}: ${e.javaClass.simpleName}")
            return null
        }
        val entry = AccountEntry(info, account, AccountFlows(account), clock())
        entry.filter = FilterSender(scope, searchPauseMs) { account.setRoomFilter(it) }
        entry.jobs += entry.filter.job
        // The search starts closed: a filter the facade kept (a search open when the process
        // ended) is cleared.
        entry.filter.now("")
        entry.jobs += scope.launch { watchState(entry) }
        entry.jobs += scope.launch { entry.flows.notices.collect { onNotice(entry, it) } }
        entry.jobs += scope.launch {
            // Off the main thread; a slow screen gets the newest list, not every one.
            combine(entry.flows.roomList, entry.foldedFlow, entry.searchFoldedFlow) { list, folded, searchFolded ->
                Triple(list, folded, searchFolded)
            }
                .conflate()
                .collect { (list, folded, searchFolded) ->
                    val view = RoomListView.of(list, folded, searchFolded)
                    entry.viewFlow.value = view
                    // The open room's latest row, for when the list no longer holds it (archived).
                    navFlow.value.room?.takeIf { it.serverId == entry.serverId }?.let { room ->
                        view.row(room.rid)?.let { entry.openRowFlow.value = it }
                    }
                }
        }
        return entry
    }

    private fun closeEntry(entry: AccountEntry) {
        entry.jobs.forEach { it.cancel() }
        updateNav {
            it.copy(
                room = it.room?.takeIf { r -> r.serverId != entry.serverId },
                notices = it.notices?.takeIf { id -> id != entry.serverId },
            )
        }
        dropDrafts(entry.serverId)
        avatarEvents.dropAccount(entry.serverId)
        roomRequestFlow.update { it?.takeIf { request -> request.serverId != entry.serverId } }
        // AccountFlows first: it removes the observer, which a closed account cannot.
        entry.flows.close()
        entry.account.close()
    }

    private suspend fun watchState(entry: AccountEntry) {
        var lastPhase: String? = null
        var wasSignedIn = false
        var lastUser: String? = null
        var wasOnline = false
        entry.flows.state.collect { snapshot ->
            val phase = snapshot.phase.javaClass.simpleName
            if (phase != lastPhase) {
                lastPhase = phase
                log("account ${entry.serverId}: $phase")
            }
            // The saved user changes with a sign-in or a sign-out, the server's version once the
            // account knows it (set before this state); a removed server's info is empty and kept
            // from before.
            val info = entry.account.info()
            if (info.url.isNotEmpty() && info != entry.infoFlow.value) entry.infoFlow.value = info
            entry.timedFlow.value = TimedSnapshot(snapshot, clock())
            if (snapshot.phase is AccountPhase.SignedIn) entry.errorFlow.value = null
            val signedIn = snapshot.phase == AccountPhase.SignedIn || snapshot.phase == AccountPhase.Suspended
            val user = snapshot.me?.userId
            // Signed out, or another user signed in between two states this saw.
            if (wasSignedIn && (!signedIn || user != null && lastUser != null && user != lastUser)) signedOut(entry)
            if (signedIn && user != null) draftsOf(entry.serverId, user)
            // Signed in (again), or back online: avatars that failed meanwhile are asked again.
            val online = signedIn && snapshot.connection is Connection.Online
            if (signedIn && !wasSignedIn || online && !wasOnline) avatarEvents.retry(entry.serverId)
            wasOnline = online
            wasSignedIn = signedIn
            // Each user who signs in here gets their own folded sections back.
            val username = entry.info.username
            if (signedIn && username != null) {
                entry.foldMemory.signedIn(username, entry.foldedFlow.value)?.let { entry.foldedFlow.value = it }
            }
            if (!signedIn) lastUser = null else if (user != null) lastUser = user
            entry.browserFlow.update { pending ->
                pending?.takeIf { BrowserRules.stillPending(it, snapshot.revision, snapshot.login?.browser) }
            }
        }
    }

    /**
     * The account left the signed-in phases (or another user signed in): its search, its open
     * room and account screen, and its images go. The drafts stay for the same user's next
     * sign-in ([draftsOf]; a sign-out of the user's own drops them, [logout]).
     */
    private fun signedOut(entry: AccountEntry) {
        closeSearch(entry)
        entry.openRowFlow.value = null
        updateNav {
            it.copy(
                room = it.room?.takeIf { room -> room.serverId != entry.serverId },
                accountScreen = it.accountScreen?.takeIf { id -> id != entry.serverId },
            )
        }
        avatarEvents.dropAccount(entry.serverId)
    }

    private fun onNotice(entry: AccountEntry, notice: AccountNotice) {
        when (notice) {
            // The state shows these: the sign-out reason on the login screen, the end of a
            // browser login in LoginScreen.browser.
            is AccountNotice.SignedOut, AccountNotice.BrowserLoginEnded -> Unit
            is AccountNotice.AvatarChanged -> {
                avatarEvents.changed(entry.serverId, notice.username, notice.userId, notice.rid)
                // A discussion shows its parent's picture under its own address.
                for (rid in notice.discussions) avatarEvents.changed(entry.serverId, null, null, rid)
            }
            is AccountNotice.LoginProgress -> apply(LinkRouter.progress(entry.serverId, notice.outcome))
            is AccountNotice.LoginFailed ->
                ErrorText.loginFailed(label(entry), notice.error, entry.lastLoginInBrowser)?.let(::post)
            is AccountNotice.TokenNotSaved -> post(text("app.token_not_saved"))
            is AccountNotice.SecretsNotDeleted -> post(text("app.secrets_not_deleted"))
        }
    }

    // Account calls. Each runs on the scope; a login call's error shows on the login screen.

    /** The name of [entry] as the user can tell it from the others (see [Labels]). */
    fun label(entry: AccountEntry): String =
        Labels.workspace(entry.info.name, entry.info.url, accountsFlow.value.map { it.info.name })

    /**
     * [showError]: the call's error goes to the login screen. Not for reloading the options,
     * whose failure the state shows (`LoginScreen.options_error`).
     */
    private fun loginCall(serverId: String, showError: Boolean = true, block: suspend (AccountEntry) -> Unit) {
        val entry = entry(serverId) ?: return
        entry.errorFlow.value = null
        entry.inFlightFlow.update { it + 1 }
        scope.launch {
            try {
                block(entry)
            } catch (e: FfiException) {
                val info = ErrorText.info(e)
                log("login call failed: ${e.javaClass.simpleName}")
                if (showError && ErrorText.worthTelling(info)) entry.errorFlow.value = ErrorText.of(info)
            } finally {
                entry.inFlightFlow.update { it - 1 }
            }
        }
    }

    /** The password is passed on and not kept. */
    fun loginPassword(serverId: String, user: String, password: String) = loginCall(serverId) {
        it.lastLoginInBrowser = false
        it.account.loginPassword(user, password)
    }

    fun submitCode(serverId: String, code: String) = loginCall(serverId) { it.account.submitTwoFactorCode(code) }

    fun reloadLoginOptions(serverId: String) =
        loginCall(serverId, showError = false) { it.account.reloadLoginOptions() }

    /** Asks for a new e-mailed code; one request at a time (a double tap mails one code). */
    fun resendCode(serverId: String) {
        val entry = entry(serverId) ?: return
        if (!entry.resendingFlow.compareAndSet(expect = false, update = true)) return
        entry.errorFlow.value = null
        scope.launch {
            try {
                entry.account.resendEmailCode()
                post(text("login.tfa_resent"))
            } catch (e: FfiException) {
                if (ErrorText.worthTelling(ErrorText.info(e))) entry.errorFlow.value = ErrorText.of(e)
            } finally {
                entry.resendingFlow.value = false
            }
        }
    }

    fun cancelLogin(serverId: String) {
        val entry = entry(serverId) ?: return
        entry.errorFlow.value = null
        scope.launch { entry.account.cancelLogin() }
    }

    /** Starts a browser login with [service] (null: the server's web app) and opens it. */
    fun beginBrowserLogin(serverId: String, service: LoginService?) = loginCall(serverId) { entry ->
        val request = entry.account.beginBrowserLogin(service?.name)
        entry.lastLoginInBrowser = true
        entry.browserFlow.value = BrowserPending(
            url = request.url,
            service = service?.name,
            offerContinue = service?.offerBrowserContinue == true,
            sinceRevision = entry.account.state().revision,
        )
        browserOpenChannel.send(BrowserOpen(entry.serverId, request.url))
    }

    /** "Continue from browser": the server's web app replaces the pending SAML login. */
    fun continueFromBrowser(serverId: String) = beginBrowserLogin(serverId, null)

    private fun requeueBrowserOpen(open: BrowserOpen) {
        browserOpenChannel.trySend(open)
    }

    fun openBrowserAgain(serverId: String) {
        val pending = entry(serverId)?.browser?.value ?: return
        browserOpenChannel.trySend(BrowserOpen(serverId, pending.url))
    }

    fun confirmAccount(serverId: String, confirmationId: ULong, accept: Boolean) =
        loginCall(serverId) { it.account.confirmAccount(confirmationId, accept) }

    fun reconnect(serverId: String) {
        val entry = entry(serverId) ?: return
        scope.launch { entry.account.reconnect() }
    }

    /**
     * Signs out here, one request at a time; the server may not confirm the revoke, which is
     * then told ([ErrorText.afterLogout]).
     */
    fun logout(serverId: String) {
        val entry = entry(serverId) ?: return
        if (!entry.signingOutFlow.compareAndSet(expect = false, update = true)) return
        dropDrafts(serverId)
        scope.launch {
            try {
                entry.account.logout(false)
            } catch (e: FfiException) {
                log("logout: ${e.javaClass.simpleName}")
                ErrorText.afterLogout(ErrorText.info(e))?.let(::post)
            } finally {
                entry.signingOutFlow.value = false
            }
        }
    }

    companion object {
        /** A search is sent this long after the last keystroke. */
        const val SEARCH_PAUSE_MS = 300L
    }
}
