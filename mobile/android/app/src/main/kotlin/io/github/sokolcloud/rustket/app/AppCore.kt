package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.AccountFlows
import io.github.sokolcloud.rustket.ffi.Account
import io.github.sokolcloud.rustket.ffi.AccountInfo
import io.github.sokolcloud.rustket.ffi.AccountNotice
import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.AccountSnapshot
import io.github.sokolcloud.rustket.ffi.AppLanguage
import io.github.sokolcloud.rustket.ffi.AppSettings
import io.github.sokolcloud.rustket.ffi.BlockOutcome
import io.github.sokolcloud.rustket.ffi.ClockMode
import io.github.sokolcloud.rustket.ffi.Connection
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.FindResults
import io.github.sokolcloud.rustket.ffi.KeptMessage
import io.github.sokolcloud.rustket.ffi.LegalLinks
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.LoginService
import io.github.sokolcloud.rustket.ffi.MessagePlace
import io.github.sokolcloud.rustket.ffi.PushNote
import io.github.sokolcloud.rustket.ffi.RoomDetails
import io.github.sokolcloud.rustket.ffi.RoomKind
import io.github.sokolcloud.rustket.ffi.RoomListPrefs
import io.github.sokolcloud.rustket.ffi.RoomNotificationsChanges
import io.github.sokolcloud.rustket.ffi.RoomReading
import io.github.sokolcloud.rustket.ffi.RoomRow
import io.github.sokolcloud.rustket.ffi.Rustket
import io.github.sokolcloud.rustket.ffi.SearchBlock
import io.github.sokolcloud.rustket.ffi.SearchHit
import io.github.sokolcloud.rustket.ffi.SecretsBackend
import io.github.sokolcloud.rustket.ffi.ServerCandidate
import io.github.sokolcloud.rustket.ffi.SyncStatus
import io.github.sokolcloud.rustket.ffi.ThemeMode
import io.github.sokolcloud.rustket.ffi.TransferListener
import io.github.sokolcloud.rustket.ffi.UserRef
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong
import java.util.concurrent.atomic.AtomicReference
import kotlinx.coroutines.CoroutineExceptionHandler
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.flow.emptyFlow
import kotlinx.coroutines.flow.flatMapLatest
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.conflate
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.filterNotNull
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.firstOrNull
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.flow.flowOf
import kotlinx.coroutines.flow.getAndUpdate
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.mapNotNull
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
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
    internal val optionsFailuresFlow = MutableStateFlow(0)
    internal val browserFlow = MutableStateFlow<BrowserPending?>(null)
    internal val signingOutFlow = MutableStateFlow(false)

    /** What was said of this account's connection to a screen reader. */
    val connectionSaid = ConnectionSaid()
    internal val resendingFlow = MutableStateFlow(false)

    /** A browser login is being started here. */
    internal val startingBrowser = AtomicBoolean(false)
    internal val codeSpentFlow = MutableStateFlow(false)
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

    /** The search's people and rooms beyond the list (`Account.find`), while the search has text. */
    lateinit var find: FindSearch
        internal set

    /** The account's staged copies of files being sent ([StagedFiles]): dropped at sign-out and when the account goes. */
    lateinit var staged: StagedFiles
        internal set

    /** The account's uploads as [UploadKeeper] reads them. */
    internal val uploads = UploadSource.of(serverId, account)

    /** The account's file downloads ([Downloads]): dropped at sign-out and when the account goes. */
    lateinit var downloads: Downloads
        internal set

    /** The own status's sheet ([OwnStatusModel]): in memory for the life of the process. */
    lateinit var status: OwnStatusModel
        internal set

    /** The report sheet ([ReportModel]): in memory only, its text gone when it closes. */
    lateinit var report: ReportModel
        internal set

    /** The account's video calls ([CallsModel]): the sheet that starts one, the joins under way; in memory only. */
    lateinit var calls: CallsModel
        internal set

    /** The own profile's screen ([ProfileModel]): in memory for the life of the process. */
    lateinit var profile: ProfileModel
        internal set

    /** The profile screen's sheet that changes the own password or e-mail ([CredentialModel]): in memory only. */
    lateinit var credentials: CredentialModel
        internal set

    /** The profile screen's sheet that deletes the account ([DeleteModel]): in memory only. */
    lateinit var deletion: DeleteModel
        internal set

    /** This account was deleted from here and is signed out since: the login screen says so (in memory). */
    internal val deletedFlow = MutableStateFlow(false)
    val deleted: StateFlow<Boolean> get() = deletedFlow

    /** A deletion of this account ended without a clear answer: should the server end the session, the login screen says both (in memory). */
    internal val deletionUnsureFlow = MutableStateFlow(false)
    val deletionUnsure: StateFlow<Boolean> get() = deletionUnsureFlow

    /** The sign-ins seen here, and how many there were when the last deletion was sent. */
    @Volatile
    internal var signIns = 0

    @Volatile
    internal var signInsAtDeletion = 0

    /** The account's end-to-end encryption screens ([EncryptionModel]): in memory only. */
    lateinit var encryption: EncryptionModel
        internal set

    /** The own keys' sheets: the passphrase change, the reset's warning. */
    lateinit var keys: KeysModel
        internal set

    /** This account's own keys were reset and it is signed out since: the login screen says so (in memory). */
    internal val keysResetFlow = MutableStateFlow(false)
    val keysReset: StateFlow<Boolean> get() = keysResetFlow
    internal lateinit var encryptionCalls: EncryptionCalls

    /** Says which messages went with their room. */
    internal lateinit var lost: LostMessages
    internal val jobs = mutableListOf<Job>()

    /** Takes the facade's states into [timedFlow] (a test that sets one of its own ends it first). */
    internal lateinit var watcher: Job

    /** Whether the last login this app started here was a browser login (for its timeout). */
    @Volatile
    internal var lastLoginInBrowser = false

    /** The latest state with its arrival time. */
    val timed: StateFlow<TimedSnapshot> = timedFlow.asStateFlow()

    /** The error of this account's last login call, for its login screen. */
    val error: StateFlow<LocalizedText?> = errorFlow.asStateFlow()

    /** Login calls that have not answered yet (the form stays locked meanwhile). */
    val inFlight: StateFlow<Int> = inFlightFlow.asStateFlow()

    /** How many reloads of the login options failed: a failure like the one before changes nothing else. */
    val optionsFailures: StateFlow<Int> = optionsFailuresFlow.asStateFlow()

    val browser: StateFlow<BrowserPending?> = browserFlow.asStateFlow()

    /** A `logout` of ours has not answered yet. */
    val signingOut: StateFlow<Boolean> = signingOutFlow.asStateFlow()

    /** A `resend_email_code` of ours has not answered yet. */
    val resending: StateFlow<Boolean> = resendingFlow.asStateFlow()

    /** Too many wrong tries ended the e-mailed code of the two-factor round ([LoginRules.codeSpent]). */
    val codeSpent: StateFlow<Boolean> = codeSpentFlow.asStateFlow()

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

/** The server id of the account last chosen, kept over the process's end. */
interface LastAccount {
    fun get(): String?

    fun set(serverId: String)

    companion object {
        val NONE = object : LastAccount {
            override fun get(): String? = null

            override fun set(serverId: String) = Unit
        }
    }
}

/** What a message's action button does. */
sealed interface UserAction {
    /** Opens room [rid] of account [serverId], or its thread [tmid] over it. */
    data class OpenRoom(val serverId: String, val rid: String, val tmid: String?) : UserAction

    /** Shows message [messageId] of [room] again (in its thread [threadId]; at [tsMs] when known): a failed reveal's Retry. */
    data class Show(val room: io.github.sokolcloud.rustket.app.OpenRoom, val threadId: String?, val messageId: String, val tsMs: Long?) : UserAction
}

/** Something to tell the user once (a snackbar), with an [action] it offers ([label] names it). */
data class UserMessage(val id: Long, val text: LocalizedText, val action: UserAction? = null, val label: LocalizedText? = null)

/**
 * The app's one core object, owned by the Application: the `Rustket`, its start and the
 * lifecycle calls ([lifecycle]), the accounts with one [AccountFlows] each, the navigation
 * state, link handling and every call the screens make. Calls into the core run on [scope]
 * (a background dispatcher), never on the main thread; screens collect the flows.
 */
class AppCore(
    private val rustket: Rustket,
    val debug: Boolean,
    /** Monotonic milliseconds: for what measures a duration (countdowns, delays, a snapshot's age). */
    val clock: () -> Long,
    private val log: (String) -> Unit,
    private val avatarEvents: AvatarEvents = AvatarEvents.NONE,
    /** The pause in typing after which a search is sent. */
    private val searchPauseMs: Long = SEARCH_PAUSE_MS,
    /** Wall-clock Unix milliseconds: for a moment in calendar time (a status's expiry, today's date). */
    val wallClock: () -> Long = System::currentTimeMillis,
    /** Whether an account's state lets the own-account screens write ([StatusText.online]; a seam for tests without a session). */
    private val connected: (AccountSnapshot) -> Boolean = StatusText::online,
    /** The pause in typing after which a room's message search is asked (the desktop's search panel's). */
    private val messageSearchPauseMs: Long = MessageSearchRules.PAUSE_MS,
    /** `BuildConfig.VERSION_NAME` and `GIT_REVISION`, for the account screen's [BuildLine]. */
    val versionName: String = "",
    val revision: String = "",
    /** The platform's player for one sound, and the audio focus; without them there is no [audio]. */
    newSound: (() -> SoundEngine)? = null,
    audioFocus: AudioFocus? = null,
    /** Whether a downloaded file is still on the disk. */
    private val fileExists: (String) -> Boolean = { java.io.File(it).isFile },
    /** Where picked files are copied before they are sent (`<cacheDir>/rustket/outgoing`); null: no sending (tests). */
    private val outgoingDir: java.io.File? = null,
    /** A MIME type's file extension (`MimeTypeMap`), for a picked item without a name. */
    private val extensionOf: (String) -> String? = { null },
    /** The facade's calls that open and make rooms from what was found (tests answer them). */
    private val startCalls: StartCalls = StartCalls.FFI,
    /** The facade's plain functions of the composer's suggestions (tests answer them). */
    private val suggestCalls: SuggestCalls = SuggestCalls.FFI,
    /** The facade's own-status calls of an account (tests answer them). */
    private val statusCalls: (Account) -> StatusCalls = StatusCalls::of,
    /** The facade's own-profile calls of an account (tests answer them). */
    private val profileCalls: (Account) -> ProfileCalls = ProfileCalls::of,
    /** The facade's own password and e-mail calls of an account (tests answer them). */
    private val credentialCalls: (Account) -> CredentialCalls = CredentialCalls::of,
    /** The facade's deletion of an own account (tests answer it). */
    private val deleteCalls: (Account) -> DeleteCalls = DeleteCalls::of,
    /** The facade's own phase of an account, asked at the end of a deletion (tests give a reason of the server). */
    private val accountPhase: (Account) -> AccountPhase = { it.state().phase },
    /** The facade's word on the messages whose room went (tests answer it). */
    private val keptCalls: (Account) -> KeptCalls = KeptCalls::of,
    /** The facade's end-to-end encryption calls of an account (tests answer them). */
    private val encryptionCalls: (Account) -> EncryptionCalls = EncryptionCalls::of,
    private val keyCalls: (Account) -> KeyCalls = KeyCalls::of,
    /** `Account.report_user` (tests answer it). */
    private val reportUser: suspend (Account, String, String) -> Unit = { account, userId, description -> account.reportUser(userId, description) },
    /** `Account.block_person` (tests answer it): the user id, the user name, the card's room if any, block or unblock. */
    private val blockPerson: suspend (Account, String, String, String?, Boolean) -> BlockOutcome =
        { account, userId, username, rid, on -> account.blockPerson(userId, username, rid, on) },
    /** The facade's bound of a report's description (`report_max_chars`), read when first needed. */
    private val reportMax: () -> Int = { io.github.sokolcloud.rustket.ffi.reportMaxChars().toInt() },
    /** The facade's video-call calls of an account (tests answer them). */
    private val callCalls: (Account) -> CallCalls = CallCalls::of,
    /** The device's time zone now (read at each use: it may change while the app runs). */
    private val zone: () -> ZoneId = ZoneId::systemDefault,
    /** Android's notifications and Firebase (decisions of docs/mobile.md, Push notifications); none in tests. */
    private val push: PushPlatform = PushPlatform.NONE,
    /** The facade's push calls (tests answer them). */
    private val pushCalls: PushCalls = PushCalls.of(rustket, ""),
    /** The facade's calls behind a notification's buttons (tests answer them). */
    private val quickCalls: QuickCalls = QuickCalls.FFI,
    /** The facade's lifecycle calls (tests record them). */
    private val lifeCalls: LifeCalls = LifeCalls.of(rustket),
    /** The facade's terms calls (tests answer them). */
    private val termsCalls: TermsCalls = TermsCalls.of(rustket),
    /** How long after the process's start a push that cannot be read yet waits for the core's ([awaitStartForPush]). */
    private val pushStartWaitMs: Long = PUSH_START_WAIT_MS,
    /** How long a tapped notification's room may take to arrive in its account's list. */
    private val pushRoomWaitMs: Long = PUSH_ROOM_WAIT_MS,
    /** How long a room or thread is on screen before its notification goes ([onSeen]). */
    private val seenMs: Long = SEEN_MS,
    /** How long a held call's address may wait at most before its age is looked at (tests shorten it). */
    private val callLookMs: Long = CallRules.OPEN_MS,
    /** [CallRules.HANDED_MS] (tests shorten it). */
    private val callHandedMs: Long = CallRules.HANDED_MS,
    /** Keeps the process while files are sent, and says what failed meanwhile ([UploadKeeper]). */
    val uploadHold: UploadHold = UploadHold.NONE,
    /** The store's calls of the age check (tests answer them). */
    ageCalls: AgeCalls = AgeCalls.NONE,
    /** How long the push token's start ([awaitAgeCheck]) and [tellCutUploads] wait for the first answer of the age check. */
    private val ageWaitMs: Long = AGE_WAIT_MS,
    /** Which account was in use when an earlier process ended. */
    private val lastAccount: LastAccount = LastAccount.NONE,
) {
    private val scope = CoroutineScope(
        SupervisorJob() + Dispatchers.Default + CoroutineExceptionHandler { _, e ->
            // Only the class: a message could quote what the user typed.
            log("unexpected ${e.javaClass.name}")
        },
    )

    /** The files being sent after the app is left; the platform's side ([uploadHold]) asks and cancels here. */
    val uploads = UploadKeeper(scope, uploadHold, log)
    private val accountsLock = Mutex()
    private val accountsFlow = MutableStateFlow<List<AccountEntry>>(emptyList())
    private val navFlow = MutableStateFlow(NavState())

    /** Counts the changes of [navFlow], each after it. */
    private val navChanges = MutableStateFlow(0L)

    /** The way of the viewer's picture along its room's pictures ([switchPictures]). */
    private val turnerFlow = MutableStateFlow<PictureTurner?>(null)
    private var turnerJob: Job? = null

    /** The picture a restored state had open and the navigation it opens over, until it is there or given up ([reopen]). */
    @Volatile private var reopening: Pair<SavedPicture, NavState>? = null
    @Volatile private var reopenJob: Job? = null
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
    /**
     * The sessions of the rooms under the one on screen ([NavState.below]): kept open and hidden,
     * so that Back returns to a room as it was (its place, a preview's handle); each ends when its
     * room leaves the stack. Under its own lock.
     */
    private val keptSessions = HashMap<OpenRoom, RoomSession>()
    /**
     * The accounts whose rooms' "signed out" was said since a room of theirs last opened anew: a
     * sign-out closes every room of the stack, and each comes on screen in turn. Under its own lock.
     */
    private val signedOutSaid = HashSet<String>()
    /** The chain showing a message ([showMessage]); a newer one replaces it. */
    private var showJob: Job? = null
    private val showLock = Any()
    /** The room the last open from a target opened (its target, the room id), for [ShowSteps.open]. */
    @Volatile private var lastOpened: Pair<OpenTarget, String>? = null
    private val threadSessionFlow = MutableStateFlow<RoomSession?>(null)
    private val composers = HashMap<OpenRoom, Composer>()
    private val threadComposers = HashMap<OpenThread, Composer>()

    /** The threads found gone, by [composerKey]: a reply that fails there later goes the same way ([repliesFailed]). */
    private val goneThreads = ConcurrentHashMap.newKeySet<OpenThread>()
    private val recovering = Mutex()

    /** What the next thread session of [NavState.thread] does first ([openThread]). */
    @Volatile private var threadFocus: Pair<OpenThread, ThreadFocus>? = null
    private val threadListSessionFlow = MutableStateFlow<ThreadListSession?>(null)
    private val targetSessionFlow = MutableStateFlow<TargetSession?>(null)
    private val directoryFlow = MutableStateFlow<DirectoryModel?>(null)
    private val pickerFlow = MutableStateFlow<RoomPicker?>(null)
    private val searchAllHolder = SearchAllHolder { serverId, start -> makeSearchAll(serverId, start) }

    private val messageSearchFlow = MutableStateFlow<MessageSearch?>(null)
    /** The searches of the rooms on the stack ([NavState.search] and the layers' under it), by room. */
    private val searchModels = HashMap<OpenRoom, MessageSearch>()
    /** The texts the searches of the rooms start with: restored after a process death ([restoreNav]), handed over by "More in this room" ([openRoomSearch]). */
    private val searchStart = HashMap<OpenRoom, String>()
    private val panelFlow = MutableStateFlow<Map<PanelKey, PanelModel>>(emptyMap())
    /** Rooms the user is leaving: their end is said by the action ("You left the room"), not as a room that went away. */
    private val leaving = HashSet<OpenRoom>()
    /** The rooms' actions under way (one at a time per room, whichever screen started it). */
    private val roomActions = RoomActionGate()

    /** The changes of rooms' notification settings under way (the details' page, the room list's sheet). */
    private val notifyGate = NotifyGate()
    private val roomSheetFlow = MutableStateFlow<RoomSheet?>(null)
    /** The user's card open as a sheet ([openCard]). */
    private val cardFlow = MutableStateFlow<UserCardModel?>(null)
    /** The room's invite link shown as a sheet over its members ([openInviteLink]); held only here, in memory. */
    private val inviteLinkFlow = MutableStateFlow<InviteLinkModel?>(null)
    /** The partners' cards on the details of one-to-one direct messages, by room; under their own lock. */
    private val partnerCards = HashMap<OpenRoom, UserCardModel>()
    private val newFlow = MutableStateFlow<NewScreen?>(null)
    /** The fields the next form of [NavState.create] starts with ([restoreNav]). */
    @Volatile private var formStart: Pair<OpenNew, FormFields>? = null
    /** What a form over a room starts with: restored after a process death ([restoreNav]), or left by one that could not ask ([switchPanels]). */
    private val keptForms = KeptForms()
    /** How often the words of each workspace's forms went ([dropForms]), under [panelFlow]'s lock. */
    private val formDrops = HashMap<String, Int>()
    /** What the next thread list session of [NavState.threadList] shows first ([openThreadList], [restoreNav]). */
    @Volatile private var listStart: Pair<OpenThreadList, ThreadQuery>? = null
    private val draftOwners = DraftOwners()

    /** The questions before a sign-out or a server's removal ([LeaveGuard]). */
    private val leaveGuard = LeaveGuard(
        scope,
        pending = { id -> entry(id)?.encryptionCalls?.pending() ?: false },
        unsent = ::unsentOf,
        logout = ::logout,
        log = log,
        shown = { id -> navFlow.value.selected == id },
    )

    /** The sign-out's or the removal's ask, warning or confirmation on screen. */
    val leave: StateFlow<LeaveAsk?> = leaveGuard.state

    /** The app's one sound at a time; null without a platform player (tests). */
    val audio: AudioController? = if (newSound != null && audioFocus != null) {
        AudioController(scope, newSound, audioFocus) { track ->
            entry(track.serverId)?.downloads?.await(track.url, track.name) ?: throw DownloadFailed(null)
        }
    } else {
        null
    }
    private val ids = AtomicLong(1)

    /** When this process made its core: a copy for an avatar older than that is an earlier process's. */
    private val bornAtMs = System.currentTimeMillis()

    /** The outgoing directories there before this process made one: an earlier process's, whatever the clock says. */
    private val leftBefore: Set<String> = outgoingDir?.list()?.toHashSet().orEmpty()

    /** Links handed to [handleLink] (for the instrumented tests). */
    internal val linksTaken = AtomicInteger()

    /**
     * Whether the terms of use are pending (read here, before the first decision about
     * resuming) and their acceptance (mobile/android/README.md, "Terms of use").
     */
    private val termsModel: TermsModel = TermsModel(
        termsCalls,
        scope,
        started = { lifecycle.state.first { it == StartState.Started } },
        accepted = { lifecycle.released() },
        log = log,
    )

    /** The terms screen's state; while [TermsState.pending] it is the only screen ([ScreenRules.decide]). */
    val terms: StateFlow<TermsState> = termsModel.state

    /** The age check of an installation from the store (mobile/android/README.md, "Age check"). */
    private val ageModel = AgeModel(ageCalls, scope, clock, ::ageChanged, log)

    /** The age check's state; while [AgeState.closed] its screen is the only one ([ScreenRules.decide]). */
    val age: StateFlow<AgeState> = ageModel.state

    /** "Check again" on the closed app's screen. */
    fun checkAge() = ageModel.again()

    /** Waits until the age check does not close the app. */
    suspend fun awaitAgeOpen() {
        age.first { it.closed == null }
    }

    /**
     * The age check [closed] the app or opened it ([age] says so already). Closed: the core is
     * suspended, no further file is accepted, no sound plays, no notification stays and no device token is
     * wanted (the conditions of [pushTokens] read [age]); what is on the device stays there.
     */
    private fun ageChanged(closed: Boolean) {
        if (closed) {
            // First, as a switch-off: a process that ends in between clears at its next start.
            if (push.configured) push.prefs.markClear()
            lifecycle.closed()
            uploads.close()
            dropShare()
            audio?.stop()
            pushCancels.all()
        } else {
            lifecycle.released()
            uploads.open()
        }
        pushTokens.check()
    }

    /** The public pages: the terms of use, the privacy policy, support (the facade's addresses). */
    val legalLinks: LegalLinks = io.github.sokolcloud.rustket.ffi.legalLinks()

    /** "I agree": records the acceptance; the core resumes once it is saved, if an activity is started. */
    fun acceptTerms() = termsModel.accept()

    /**
     * The one check in front of everything that comes from outside the app (a `rocketchat://`
     * link, a notification's tap, another app's share): false while the terms are pending or the app is closed by the
     * age check (which no log line says), and the caller then drops it (not kept for later: a link
     * can carry a credential). [what] names the entry in the log, nothing of its content.
     */
    fun fromOutside(what: String): Boolean {
        val pending = termsModel.pending
        if (TermsRules.takesFromOutside(pending) && !ageModel.closed) return true
        outsideDropped.incrementAndGet()
        if (pending) log("$what dropped: the terms are pending")
        return false
    }

    /** What [fromOutside] dropped (for the tests). */
    internal val outsideDropped = AtomicInteger()

    private val secretsFlow = MutableStateFlow<SecretsBackend?>(null)

    /** Where the secrets are kept, as last read; null before. */
    val secrets: StateFlow<SecretsBackend?> = secretsFlow.asStateFlow()

    private suspend fun readSecrets() {
        secretsFlow.value = lifeCalls.secretsStatus()
    }

    val lifecycle: LifecycleDriver = LifecycleDriver(
        core = object : CoreLifecycle {
            override suspend fun start() {
                // No session before an activity starts: a process started for a push stays
                // suspended (a session would show the user online, and the server would then
                // send no pushes); the first activity's start resumes it.
                lifeCalls.beginSuspended()
                lifeCalls.start()
                refreshAccounts()
                sweepOutgoing()
                prefsFlow.value = rustket.roomListPrefs()
                readRuleFlow.value = rustket.markReadOnOpen()
            }

            override suspend fun suspendAll() {
                lifeCalls.suspend()
            }

            override fun resumeAll() {
                lifeCalls.resume()
            }

            override suspend fun secretsStatus() = readSecrets()
        },
        scope = scope,
        describe = { e ->
            val error = if (e is FfiException) ErrorText.of(e) else text("mobile.error.internal")
            text("mobile.app.start_failed", "error" to error)
        },
        log = log,
        gated = { termsModel.pending || ageModel.closed },
    )

    /**
     * The app's theme, language and clock, read synchronously here (before `start` answers: the
     * first frame has them) and written through the core once it has started.
     */
    private val appSettingsModel = AppSettingsModel(
        initial = rustket.appSettings(),
        scope = scope,
        started = { lifecycle.state.first { it == StartState.Started } },
        write = rustket::setAppSettings,
    )

    /** The app's settings as shown: a change of the user shows here at once ([setAppSettings]). */
    val appSettings: StateFlow<AppSettings> = appSettingsModel.settings

    // Push notifications (docs/mobile.md, Push notifications).

    private val foregroundFlow = MutableStateFlow(false)

    /** Whether one of the app's activities is started (the app is in the foreground). */
    val foreground: StateFlow<Boolean> = foregroundFlow.asStateFlow()

    private val pushAllowedFlow = MutableStateFlow(push.allowed())
    private val permissionAskChannel = Channel<Unit>(Channel.CONFLATED)
    private val pushTokens = PushTokens(
        scope,
        push.configured,
        // Closed by the age check is as switched off; the person's switch stays as it is.
        { !ageModel.closed && push.allowed() },
        ::someoneSignedIn,
        push::messaging,
        pushCalls,
        push.prefs,
        push::delivers,
        log = log,
    )
    private val pushCancels = PushCancels(push.shelf)
    private val pushCount = AtomicLong()

    /** The buttons of the notifications ([NotificationActions]). */
    val notificationActions = NotificationActions(
        quickCalls,
        pushCancels,
        push,
        open = ::fromOutside,
        closed = { ageModel.closed },
        account = ::accountForAction,
        inField = ::replyInField,
        later = { scope.launch { it() } },
        log = log,
    )

    /** Until when (on [clock]) pushes that cannot be read yet wait for the core's start: one bound for them all. */
    private val pushWaitEndsAt = clock() + pushStartWaitMs

    /** Whether this build can receive notifications (it was given a Firebase project). */
    val pushConfigured: Boolean get() = push.configured

    /** Asks for the notification permission: the activity takes each while it is started. */
    val permissionAsks: Flow<Unit> = whileOpen(permissionAskChannel)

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

    /** The way of the viewer's picture along the pictures around it. */
    val pictures: StateFlow<PictureTurner?> = turnerFlow.asStateFlow()

    /** The open thread of the thread screen ([NavState.thread]), over the room's [session]. */
    val threadSession: StateFlow<RoomSession?> = threadSessionFlow.asStateFlow()

    /**
     * The room's thread list ([NavState.threadList]), over the room's [session]: it stays while
     * a thread opened from it covers it, and ends when the list is left for good.
     */
    val threadListSession: StateFlow<ThreadListSession?> = threadListSessionFlow.asStateFlow()

    /** The open of the room on the "Opening…" screen ([NavState.opening]); kept across a rotation. */
    val targetSession: StateFlow<TargetSession?> = targetSessionFlow.asStateFlow()

    /** The directory on screen ([NavState.directory]); kept across a rotation, dropped when it is left. */
    val directory: StateFlow<DirectoryModel?> = directoryFlow.asStateFlow()

    /** The page that picks a room on screen ([NavState.pick]); kept across a rotation, dropped when it is left. */
    val picker: StateFlow<RoomPicker?> = pickerFlow.asStateFlow()

    /**
     * The search of every room on screen ([NavState.searchAll]): its facade handle and its last
     * snapshot live here, so that they survive a rotation and a room opened from a hit over it;
     * dropped (detached once) when the destination leaves the navigation.
     */
    val searchAll: StateFlow<SearchAll?> = searchAllHolder.model

    /**
     * The search of the room on screen ([NavState.search]); kept across a rotation and while a
     * hit is shown in the room or its thread, dropped when the search is closed.
     */
    val messageSearch: StateFlow<MessageSearch?> = messageSearchFlow.asStateFlow()

    /**
     * The models of the screens over the rooms of the stack ([NavState.panels] and the layers'
     * under it): kept while their screen is on the navigation (a rotation, a message shown in the
     * room, another room over it), dropped when it is left.
     */
    val panels: StateFlow<Map<PanelKey, PanelModel>> = panelFlow.asStateFlow()

    /** The room list's sheet of a room's actions (a long press on its row), while it is open. */
    val roomSheet: StateFlow<RoomSheet?> = roomSheetFlow.asStateFlow()

    /** The user's card shown as a sheet over the screen it was opened from, while it is open ([openCard]). */
    val card: StateFlow<UserCardModel?> = cardFlow.asStateFlow()

    /**
     * The invite link's sheet over a room's members while it is open ([openInviteLink]): the link
     * lives only in it, never in the navigation or the saved state.
     */
    val inviteLink: StateFlow<InviteLinkModel?> = inviteLinkFlow.asStateFlow()

    /** The "new direct message" screen or the new room's form on screen ([NavState.create]); kept across a rotation. */
    val newScreen: StateFlow<NewScreen?> = newFlow.asStateFlow()

    /** Which card says a file's failure to a screen reader. */
    val failureVoices = FailureVoices()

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
    val browserOpens: Flow<BrowserOpen> = whileOpen(browserOpenChannel)

    /** What [channel] gives, held back while the app is closed by the age check: nothing opens over its screen. */
    private fun <T> whileOpen(channel: Channel<T>): Flow<T> = flow {
        for (item in channel) {
            try {
                awaitAgeOpen()
            } catch (e: CancellationException) {
                // The activity stopped meanwhile: for the next one that asks.
                channel.trySend(item)
                throw e
            }
            emit(item)
        }
    }

    fun launch() {
        notificationActions.recover()
        lifecycle.launch()
        scope.launch {
            lifecycle.state.first { it == StartState.Started }
            // No Firebase call (a token, a delete) before the terms of use are accepted: until
            // `started` the token flow does nothing.
            terms.first { !it.pending }
            awaitAgeCheck()
            pushTokens.started()
        }
        scope.launch {
            appSettings.map { it.notifications }.distinctUntilChanged().collect { on ->
                pushTokens.switch(on)
                if (!on) pushCancels.all()
            }
        }
        scope.launch {
            // The room on screen: its notification goes, and its threads'. Under an open thread it
            // is not on screen: they stay until Back shows it.
            onSeen(sessionFlow) { pushCancels.room(it.key.serverId, it.key.rid) }
        }
        scope.launch {
            // The thread on screen: its own alone.
            onSeen(threadSessionFlow) { s -> s.thread?.let { pushCancels.thread(it.serverId, it.rid, it.tmid) } }
        }
        scope.launch { roomRequestFlow.collectLatest { it?.let { request -> resolve(request) } } }
        scope.launch { navFlow.map { it.selected }.distinctUntilChanged().filterNotNull().collect(lastAccount::set) }
        scope.launch {
            // A held call's address that nothing took in time goes with a sentence; one taken, replaced or dropped ends the wait.
            callOpenFlow.collectLatest { open ->
                if (open == null) return@collectLatest
                while (!CallRules.expired(open, clock())) delay(minOf(callLookMs, CallRules.until(open) + 1 - clock()).coerceAtLeast(1))
                val gone = synchronized(callTaps) { callOpenFlow.compareAndSet(open, null).also { if (it) callTaps.forget(open.tap) } }
                if (gone) postFor(open.room, text("mobile.call.expired"))
            }
        }
        scope.launch {
            // The room first: a room opened from a target takes its handle from the target's
            // session before that session ends.
            navFlow.map { Triple(it.room, it.opening, ScreenRules.stackRooms(it)) }.distinctUntilChanged().collect { (room, opening, stack) ->
                switchRoom(room, stack)
                switchOpening(opening)
            }
        }
        scope.launch { navFlow.map { it.directory }.distinctUntilChanged().collect(::switchDirectory) }
        scope.launch { navFlow.map { it.pick }.distinctUntilChanged().collect(::switchPicker) }
        scope.launch { navFlow.map { nav -> nav.media?.takeIf { it.kind == MediaKind.PICTURE } }.distinctUntilChanged().collect(::switchPictures) }
        scope.launch {
            // Also the accounts: a search restored after a process death waits for its account.
            navFlow.map { it.searchAll }
                .combine(accountsFlow) { id, list -> id?.takeIf { list.any { e -> e.serverId == id } } }
                .distinctUntilChanged()
                .collect(searchAllHolder::switch)
        }
        scope.launch { navFlow.map { PanelRules.searchRooms(it) to it.search?.room }.distinctUntilChanged().collect { (live, top) -> switchMessageSearch(live, top) } }
        scope.launch { navFlow.map(PanelRules::liveKeys).distinctUntilChanged().collect(::switchPanels) }
        scope.launch {
            // A list restored behind another screen asks once it comes to the front.
            navFlow.map(PanelRules::frontKey).distinctUntilChanged().collect { key -> key?.let(::panelToFront) }
        }
        scope.launch {
            // A card belongs to the screen it was opened over: any change of the navigation closes it.
            // By the count of changes: a state left and come back to before this ran again equals the
            // last one handled, and `navFlow` would drop it with what was opened meanwhile.
            navChanges.collect {
                val nav = navFlow.value
                checkShare()
                cardFlow.value?.let { c -> if (c.over != nav && navFlow.value != c.over) closeCard(c) }
                // So does the report sheet (its text goes with it; a report under way goes on).
                for (e in accountsFlow.value) e.report.closeUnless { over -> over == nav || navFlow.value == over }
                // And the sheet that starts a call (a start under way goes on, nothing is joined after it).
                for (e in accountsFlow.value) e.calls.closeUnless { over -> over == nav || navFlow.value == over }
                // Each model below is closed only if its screen is not on screen now: decided under the
                // model's lock against the navigation as it is then (`closeUnless`), so that this pass,
                // if it runs late for an older state, cannot close a model opened since. The decisions
                // of one pass are taken one after another: when the navigation changed meanwhile, the
                // count has too, and a pass for the state now follows.
                closeModels(nav)
                // So does the invite link's sheet (the link goes with it).
                inviteLinkFlow.value?.let { l -> if (l.over != nav && navFlow.value != l.over) closeInviteLink(l) }
            }
        }
        scope.launch {
            // A search restored behind its room asks its text once it comes to the front.
            navFlow.map { n -> n.search?.takeIf { it.front }?.room }.distinctUntilChanged().collect { room ->
                messageSearchFlow.value?.takeIf { room != null && it.key == room }?.toFront()
            }
        }
        scope.launch {
            // Also the accounts: a form restored after a process death waits for its account.
            navFlow.map { it.create }
                .combine(accountsFlow) { c, list -> c?.takeIf { list.any { e -> e.serverId == c.serverId } } }
                .distinctUntilChanged()
                .collect(::switchNew)
        }
        scope.launch {
            // The room list comes back to the front (a room opened from its search left): the
            // search's people and rooms are asked again, since that room may have changed them.
            navFlow.map(ScreenRules::listInFront).distinctUntilChanged().collect { id ->
                val entry = id?.let(::entry) ?: return@collect
                if (entry.searchFlow.value != null) entry.find.again()
            }
        }
        scope.launch { navFlow.map { ScreenRules.thread(it) }.distinctUntilChanged().collect(::switchThread) }
        scope.launch { navFlow.map { it.text }.distinctUntilChanged().collectLatest { it?.let { text -> closeWhenGone(text) } } }
        scope.launch { navFlow.map { ScreenRules.threadList(it) }.distinctUntilChanged().collect(::switchThreadList) }
        // A sound stops when its room or thread screen is left for good.
        audio?.let { a -> scope.launch { navFlow.collect { nav -> a.stopWhere { !it.place.kept(nav) } } } }
        scope.launch {
            // One writer, in order; a burst of changes writes the last.
            for (prefs in prefsWrites) rustket.setRoomListPrefs(prefs)
        }
        scope.launch {
            for (on in readRuleWrites) rustket.setMarkReadOnOpen(on)
        }
    }

    /**
     * The end of the process's first age check, at most [ageWaitMs]: a closed app would make a
     * token at each start only to delete it. Nothing to wait for in an installation from elsewhere
     * or without an activity; the core may have started before the first one, which gets
     * [ACTIVITY_WAIT_MS] to come. A clear that an earlier process did not finish may be a closed
     * app's: while a token would be wanted, that activity is waited for however long it takes.
     */
    private suspend fun awaitAgeCheck() {
        if (!ageModel.asks) return
        if (push.prefs.clearPending() && appSettings.value.notifications && push.allowed() && someoneSignedIn() != false) {
            foregroundFlow.first { it }
        }
        withTimeoutOrNull(ageWaitMs) {
            withTimeoutOrNull(ACTIVITY_WAIT_MS) { foregroundFlow.first { it } } ?: return@withTimeoutOrNull
            ageModel.firstCheck()
        }
    }

    /**
     * Tells [seen] each room (thread) of [sessions] that a person has before them for [seenMs]. Not
     * one that only shows on the way to another: the app comes back to the room it was left in
     * before the tapped notification's opens. Nor before it can show what the notification says:
     * without a connection that may be the only copy of the message ([showsAll]).
     */
    @OptIn(ExperimentalCoroutinesApi::class)
    private suspend fun onSeen(sessions: Flow<RoomSession?>, seen: (RoomSession) -> Unit) =
        sessions.flatMapLatest { s -> s?.visible?.map { on -> s.takeIf { on } } ?: flowOf(null) }
            .combine(roomRequestFlow) { s, request -> s?.takeIf { request == null } }
            .distinctUntilChanged()
            .collectLatest { s ->
                if (s == null) return@collectLatest
                delay(seenMs)
                showsAll(s).firstOrNull { it } ?: return@collectLatest
                seen(s)
            }

    /** Whether [s] shows what the server has: its account has caught up, and the rows are the server's own. */
    private fun showsAll(s: RoomSession): Flow<Boolean> {
        val lists = entry(s.key.serverId)?.flows?.roomList ?: return flowOf(false)
        return combine(lists, s.timeline) { list, t ->
            list.caughtUp && t != null && t.firstPageLoaded && !t.savedRows && t.reading != RoomReading.CATCHING_UP
        }
    }

    /** From the connectivity callback (not the main thread); the core returns at once. */
    fun networkChanged(online: Boolean) = rustket.networkChanged(online)

    /** An activity started after none was: the app is in the foreground (also the process's first). */
    fun toForeground() {
        foregroundFlow.value = true
        uploads.toForeground()
        lifecycle.foreground()
        pushCancels.notices()
        pushAllowedFlow.value = push.allowed()
        pushTokens.check()
        ageModel.foreground()
    }

    /** The last activity stopped (not for a rotation): the app is in the background. */
    fun toBackground() {
        foregroundFlow.value = false
        ageModel.background()
        uploads.toBackground()
        lifecycle.background()
    }

    /** Reads again whether the system allows notifications (an activity resumed, the permission was answered). */
    fun refreshPush() {
        val allowed = push.allowed()
        if (pushAllowedFlow.getAndUpdate { allowed } != allowed) pushTokens.check()
    }

    /** Firebase made a new device token (`onNewToken`): the current one is asked for. */
    fun pushTokenRenewed() = pushTokens.newToken()

    /**
     * Waits until the core's start succeeded or failed, at most until [pushWaitEndsAt]: Firebase
     * delivers one message after the other and gives each 20 s, so a slow start must not cost
     * every one of them a wait of its own.
     */
    private suspend fun awaitStartForPush() {
        val left = pushWaitEndsAt - clock()
        if (left > 0) withTimeoutOrNull(left) { lifecycle.state.first { it != StartState.Starting } }
    }

    /**
     * A push arrived (the messaging service, or the debug receiver), sent at [sentMs] (0: not
     * known): read by the facade, shown by the rules of [PushRules]. It is read at once, also
     * while the core has not started: the facade then takes the accounts from the config file.
     * Only when that fails, or names no account at all, the start is waited for and the push read
     * once more. One the facade still fails to read is shown as [PushNotice.UNREAD]. Logs a
     * counter and the note's kind, nothing of the push.
     */
    suspend fun pushArrived(data: Map<String, String>, sentMs: Long = 0) {
        val n = pushCount.incrementAndGet()
        var read = readPush(data)
        if (read.isFailure || read.getOrNull() == null && !pushExpected()) {
            awaitStartForPush()
            read = readPush(data)
        }
        val now = wallClock()
        val at = PushRules.sentAt(sentMs, now)
        val note = read.getOrElse { e ->
            log("push $n: ${e.javaClass.simpleName}")
            showNotice(PushNotice.UNREAD, at, now)
            return
        }
        val several = note?.accountId != null && severalAccounts(data)
        val decided = PushRules.decide(note, foregroundFlow.value, appSettings.value.notifications, several, at, now, sentMs.takeIf { it > 0 })
        val shown = decided?.act?.takeIf { termsModel.pending || !notificationActions.offered(it) }?.let { decided.withoutReply() } ?: decided
        if (shown == null || ageModel.closed) {
            log("push $n not shown (${note?.kind})")
            return
        }
        log("push $n shown (${note?.kind})")
        pushCancels.show(shown, push::show)
        // Closed while it was posted: it may have come after the others were cancelled.
        if (ageModel.closed) pushCancels.all()
    }

    /** The account of a notification's button, once the core has started; the caller bounds the wait. */
    private suspend fun accountForAction(serverId: String): Account? {
        if (lifecycle.state.first { it != StartState.Starting } != StartState.Started) return null
        val entry = entry(serverId) ?: return null
        // Before the phone's first unlock its secrets could not be read: asked again now.
        if (entry.flows.state.value.phase == AccountPhase.WaitingForSecrets) readSecrets()
        return entry.account
    }

    /** The core put [text] into the draft of [act]'s room or thread: a field that is alive here follows ([Composer.append]). */
    private fun replyInField(act: PushAct, text: String) {
        val room = OpenRoom(act.accountId, act.roomId)
        val composer = synchronized(composers) {
            if (act.threadId == null) composers[room] else threadComposers[OpenThread(act.accountId, act.roomId, act.threadId)]
        }
        composer?.append(text)
    }

    /**
     * Firebase dropped the pushes it kept while the phone was away (too many, or too old): said
     * once by [PushNotice.MISSED].
     */
    suspend fun pushesDropped() {
        if (!pushExpected()) awaitStartForPush()
        val now = wallClock()
        showNotice(PushNotice.MISSED, now, now)
    }

    /** Any exception is a failure: a panic in the core arrives as UniFFI's InternalException. */
    private fun readPush(data: Map<String, String>): Result<PushNote?> = try {
        Result.success(pushCalls.note(data))
    } catch (e: Exception) {
        Result.failure(e)
    }

    /** Whether an account is here that a push can be for; true when the facade fails to say. */
    private fun pushExpected(): Boolean = try {
        pushCalls.expected()
    } catch (_: Exception) {
        true
    }

    /** Whether the push [data] has to name its workspace; true when the facade fails to say. */
    private fun severalAccounts(data: Map<String, String>): Boolean = try {
        pushCalls.several(data)
    } catch (_: Exception) {
        true
    }

    /** [notice] by the rules of [PushRules.notice]; none when nobody here gets pushes. */
    private fun showNotice(notice: PushNotice, at: Long, now: Long) {
        val shown = PushRules.notice(notice, foregroundFlow.value, appSettings.value.notifications, termsModel.pending || ageModel.closed, at, now)
            ?.takeIf { pushExpected() }
        log("push notice ${notice.name} ${if (shown == null) "not shown" else "shown"}")
        shown?.let { pushCancels.show(it, push::show) }
    }

    /**
     * A notification's tap (or any intent with its action): the extras are checked
     * ([PushTap.target]) once the accounts are known, then the account's room is opened by the
     * list's normal path, or the account's room list shown.
     */
    fun openPush(action: String?, account: String?, room: String?, thread: String?) {
        if (action != PushTap.ACTION) return
        if (!fromOutside("notification tap")) return
        endReopen()
        scope.launch {
            lifecycle.state.first { it == StartState.Started }
            val target = PushTap.target(action, account, room, thread, accountsFlow.value.map { it.serverId }) ?: return@launch
            val entry = entry(target.accountId) ?: return@launch
            closeSearch(entry)
            val rid = target.roomId
            // The room that opens shows its failed file: the notice that offers to open it has nothing to add.
            messagesFlow.update { list -> list.filterNot { rid != null && it.action == UserAction.OpenRoom(target.accountId, rid, target.threadId) } }
            if (rid == null) {
                roomRequestFlow.value = null
                updateNav { ScreenRules.accountList(it, target.accountId) }
            } else {
                roomRequestFlow.value = RoomRequest(target.accountId, rid, null, target.threadId, listOnly = true)
            }
        }
    }

    /** The settings' switch; turning it on asks for the permission where the system needs one. */
    fun setNotifications(on: Boolean) {
        // A switch-off is marked before the setting is saved: a process that ends in between
        // clears at its next start (PushTokens; with the switch still on: a delete, then a new token).
        if (!on && push.configured && appSettings.value.notifications) push.prefs.markClear()
        appSettingsModel.update { it.copy(notifications = on) }
        if (PermissionRules.askOnSwitchOn(on, push.configured && push.mayAsk())) askPermission()
    }

    /** Asks an activity to show the system's dialog; marked as asked only when one does ([permissionLaunched]). */
    private fun askPermission() {
        permissionAskChannel.trySend(Unit)
    }

    /**
     * An activity showed the system's permission dialog: the one ask after a sign-in is spent.
     * Not before: an ask made in a process with no activity (started for a push) waits for one.
     */
    fun permissionLaunched() = push.prefs.markPermissionAsked()

    /** The settings' "Notifications" section, from the switch, the system and each signed-in account's state. */
    val pushSection: Flow<PushSection> = combine(
        appSettings,
        pushAllowedFlow,
        accountsFlow.flatMapLatest { list ->
            if (list.isEmpty()) {
                flowOf(emptyList())
            } else {
                combine(list.map { e -> e.timedFlow.map { t -> e to t.snapshot } }) { it.toList() }
            }
        },
    ) { settings, allowed, states ->
        val signedIn = states.filter { (_, s) -> s.phase == AccountPhase.SignedIn || s.phase == AccountPhase.Suspended }
        PushSettingsRules.section(push.configured, settings.notifications, allowed, signedIn.map { (e, s) -> PushAccount(e.serverId, label(e), s.push) })
    }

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

    /** The accounts with such a login. */
    private fun browserLogins(): List<String> = accountsFlow.value.filter(::browserPending).map { it.serverId }

    // Navigation

    fun select(serverId: String) {
        updateNav {
            it.copy(
                selected = serverId,
                addServer = null,
                diagnostics = false,
                thread = it.thread?.takeIf { t -> t.serverId == serverId },
                threadList = it.threadList?.takeIf { l -> l.serverId == serverId },
                // An open under way and the directory belong to the workspace left.
                opening = it.opening?.takeIf { o -> o.serverId == serverId },
                directory = it.directory?.takeIf { d -> d == serverId },
                searchAll = it.searchAll?.takeIf { d -> d == serverId },
                create = it.create?.takeIf { c -> c.serverId == serverId },
            )
        }
        // A room a link asked for in another workspace is no longer wanted.
        roomRequestFlow.update { it?.takeIf { request -> request.serverId == serverId } }
    }

    /**
     * The activity's saved navigation after the process was killed in the background: applied
     * once, only while nothing has changed the navigation since the start.
     */
    fun restoreNav(saved: SavedNav) {
        applySaved(saved)
        val nav = navFlow.value
        if (saved.picture != null && nav.room != null && nav.room == saved.room) {
            reopening = saved.picture to nav
            reopenJob = scope.launch { reopen(saved.picture, nav) }
        }
    }

    /** What a person asks for is not covered by the picture of before: it does not open any more ([reopen]). */
    private fun endReopen() {
        reopenJob?.cancel()
        reopening = null
    }

    private fun applySaved(saved: SavedNav) {
        // What was typed in a form comes back as the drafts do: only its own user's.
        val mine = saved.owned?.let { restoresDrafts(it, saved.user) } == true
        val form = saved.form?.takeIf { saved.create?.let { c -> restoresDrafts(c.serverId, saved.formUser) } == true }
        updateNav { restored(it, saved, mine, form) }
    }

    /** [it] with [saved], when nothing was opened yet; the words of the forms over rooms only when they are [mine], [form] those of a new room's. */
    private fun restored(it: NavState, saved: SavedNav, mine: Boolean, form: FormFields?): NavState {
        val restored = saved.applyTo(ScreenRules.untouched(it) ?: return it)
        // The list's filter and search text come back with it.
        restored.threadList?.let { list -> listStart = list to (saved.listQuery ?: ThreadQuery()) }
        // The new room's form comes back with what was typed in it.
        restored.create?.let { create -> formStart = create to (form ?: FormFields()) }
        // The room's settings form comes back with the user's edits; its record is read again.
        // A new discussion's form comes back with the person's words in it; so do the forms over the rooms under it.
        if (mine) for (layer in saved.layers) layer.panels?.let { p -> layer.words?.let { keptForms.put(PanelRules.top(p), it) } }
        PanelRules.top(restored)?.let { key ->
            val words = when (key.kind) {
                PanelKind.EDIT -> saved.settings
                PanelKind.START_DISCUSSION -> saved.discussion
                else -> null
            }
            words?.takeIf { mine }?.let { keptForms.put(key, it) }
        }
        // The searches come back with their texts only: their hits are asked again.
        synchronized(searchModels) {
            restored.search?.let { search -> searchStart[search.room] = saved.searchText.orEmpty() }
            for (layer in saved.layers) layer.searchText?.let { searchStart[layer.room] = it }
        }
        // The search of every room comes back with its text, asked once when it is shown.
        restored.searchAll?.let { searchAllHolder.startWith(it, saved.searchAllText.orEmpty()) }
        return it.pick?.let { share -> ScreenRules.openShare(restored, share) } ?: restored
    }

    /** Every change of the navigation: a thread stays only over its own room ([ScreenRules.normal]). */
    private fun updateNav(change: (NavState) -> NavState) {
        navFlow.update { ScreenRules.normal(change(it)) }
        navChanges.update { it + 1 }
    }

    // The room list

    /** Opens the room of [row] (tapped in the list of [serverId]). */
    fun openRoom(serverId: String, row: RoomRow) {
        val entry = entry(serverId) ?: return
        entry.openRowFlow.value = row
        roomRequestFlow.value = null
        // An open under way gives way: its answer must not take the screen from this room.
        // What was over the list is replaced (a search of the same room too, and a screen of the
        // whole window the room beside was opened from).
        updateNav { ScreenRules.fromList(it).copy(selected = serverId, room = OpenRoom(serverId, row.rid), accountScreen = null) }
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
        return threadListSessionFlow.value?.takeIf { it.key == list }?.state?.value?.let { if (it.block == null) it.query else it.query.copy(text = "") }
    }

    // Opening what was found

    /**
     * Opens [target] of [serverId] (a search's row, the directory, a mention, a link): the
     * "Opening…" screen with [title] until the facade answers, then the room's screen. [over]:
     * opened from inside the room on screen (a mention, a link), which stays under it (Back
     * returns there; a room already on the stack comes to the front instead). Otherwise it leaves
     * the room on screen; the search and the directory under it stay as they were. [fromList]:
     * a found row of the room list's search, which drops what was over the list first
     * ([ScreenRules.fromList]; only beside a room in two panes is anything there).
     */
    fun openTarget(serverId: String, target: AppTarget, title: String, over: Boolean = false, fromList: Boolean = false) {
        startOpen(serverId, target, title, over, fromList)
    }

    /** [openTarget]; the open started, or null when none did (a room of the stack came to the front, or nothing opens). */
    private fun startOpen(serverId: String, target: AppTarget, title: String, over: Boolean, fromList: Boolean = false): OpenTarget? {
        val entry = entry(serverId) ?: return null
        // Never a direct room with oneself from a tap (a mention, the directory, the search).
        if (target is AppTarget.User && NewRules.isMe(target.username, me(entry))) return null
        dropRoomRequest()
        if (over && target is AppTarget.Room) {
            val room = OpenRoom(serverId, target.rid)
            if (ScreenRules.stacked(navFlow.value, room)) {
                updateNav { ScreenRules.front(it, room, ::written) }
                return null
            }
        }
        val opening = OpenTarget(serverId, target, title, ids.getAndIncrement())
        updateNav { ScreenRules.opening(if (fromList) ScreenRules.fromList(it) else it, opening, over) }
        return opening
    }

    /** Opens the page that picks where the message of [pick] goes, over its room or thread. */
    fun openPick(pick: OpenPick) = updateNav { ScreenRules.openPick(it, pick) }

    /**
     * [line] was tapped on the page [pick]: the room opens over the message's own (Back returns
     * there), also one of the stack, since the facade checks once more that the message may go there;
     * its composer takes the message ([switchOpening]). Nothing once the page is left (a second tap).
     */
    fun pickRoom(pick: OpenPick, line: FoundLine) {
        if (NewRules.isMe((line.target as? AppTarget.User)?.username.orEmpty(), me(pick.serverId))) return
        dropRoomRequest()
        endReopen()
        val opening = OpenTarget(pick.serverId, line.target, line.title, ids.getAndIncrement(), pick = pick)
        updateNav { if (it.pick === pick) ScreenRules.openPicked(it, opening) else it }
    }

    /** Ends the search of the page left, starts the one of [pick]. */
    private fun switchPicker(pick: OpenPick?) {
        val before = pickerFlow.value
        before?.close()
        pickerFlow.value = null
        val entry = pick?.let { entry(it.serverId) } ?: return
        val modelScope = CoroutineScope(scope.coroutineContext + SupervisorJob(scope.coroutineContext[Job]))
        val model = RoomPicker(pick, modelScope, searchPauseMs, { text -> startCalls.forwardTargets(entry.account, text, pick.rooms) }, log, entry.viewFlow, entry.timedFlow, PickRules.kept(before, pick))
        // Asked before the page shows it: an answer not there yet is no "No matches".
        model.start()
        pickerFlow.value = model
        if (pick.shared != null) {
            modelScope.launch {
                entry.timedFlow.first { !ShareRules.signedIn(it.snapshot.phase) }
                // Signed out under the page: what was shared does not wait for a sign-in.
                post(ShareRules.again())
                updateNav { if (it.pick === pick) it.copy(pick = null) else it }
            }
        }
    }

    // What another app shared

    /** The share that waits for its room: on its page, or while the room picked there opens. One at a time. */
    private val shareNow = AtomicReference<Shared?>()

    @Volatile
    private var shareCopies: Job? = null
    private val leaveChannel = Channel<Unit>(Channel.CONFLATED)

    /** Back on the page of a share: the app gives way to the one the person came from (not one in the app's own task: [Shared.within]). */
    val leaves: Flow<Unit> = whileOpen(leaveChannel)

    /**
     * Another app shared [content]: its files are copied at once, and the page asks where it goes
     * ([OpenPick.share]) as soon as the accounts are known. While the terms are pending or nobody is signed
     * in nothing is kept, and the person is told to share again. A newer share takes an older one's place.
     * [within]: the app that shares runs in the app's own task.
     */
    fun takeShare(content: SharedContent<PickedItem>, within: Boolean = false) {
        if (!fromOutside("share")) {
            // The closed app says so itself.
            if (!ageModel.closed) post(ShareRules.again(terms = true))
            return
        }
        ShareRules.notices(content).forEach(::post)
        if (content.isEmpty) return
        val shared = Shared(content.text, content.files.map { SharedFile(it, ::deleteCopy) }, within)
        shareNow.getAndSet(shared)?.end()
        shareCopies = shared.start(scope, ::outgoingRoom) { item, limit, active ->
            val root = outgoingDir ?: throw java.io.IOException("no outgoing directory")
            Staging.stage(root, item, limit, extensionOf, active, prefix = Staging.SHARE_PREFIX)
        }
        scope.launch {
            lifecycle.state.first { it == StartState.Started }
            withTimeoutOrNull(SHARE_START_MS) { accountsFlow.value.forEach { e -> e.timedFlow.first { it.snapshot.phase != AccountPhase.Restoring } } }
            if (shareNow.get() !== shared) return@launch
            val ids = accountsFlow.value.map { it.serverId }
            val signedIn = ids.filter(::signedIn)
            if (signedIn.isEmpty()) {
                post(ShareRules.again())
                return@launch dropShare(shared)
            }
            dropRoomRequest()
            updateNav { nav ->
                val id = ScreenRules.selected(nav, ids)?.takeIf { it in signedIn } ?: signedIn.first()
                ScreenRules.openShare(nav, OpenPick.share(id, signedIn, shared))
            }
            shared.shown = true
            checkShare()
        }
    }

    /** What the disk has left; other apps' caches are not cleared for a share. */
    @Suppress("UsableSpace")
    private fun outgoingRoom(): Long = outgoingDir?.let { it.mkdirs(); it.usableSpace } ?: 0

    /** Waits until the files of the latest share are copied (the other app's permission may end then). */
    suspend fun shareCopied() {
        shareCopies?.join()
    }

    /** Another workspace was chosen on the page [pick]: the one under it stays as it is. */
    fun shareTo(pick: OpenPick, serverId: String) {
        val shared = pick.shared ?: return
        if (serverId == pick.serverId || !signedIn(serverId)) return
        updateNav { if (it.pick === pick) ScreenRules.openShare(it, OpenPick.share(serverId, pick.accounts, shared)) else it }
    }

    /** The share whose page was left, by whatever way, ends. */
    private fun checkShare() {
        val shared = shareNow.get()?.takeIf { it.shown } ?: return
        val nav = navFlow.value
        if (nav.pick?.shared !== shared && nav.opening?.pick?.shared !== shared) dropShare(shared)
    }

    /** Ends the waiting share ([only]: if it is this one); its page closes. */
    private fun dropShare(only: Shared? = null) {
        val shared = shareNow.get() ?: return
        if (only != null && only !== shared || !shareNow.compareAndSet(shared, null)) return
        shared.end()
        if (navFlow.value.pick?.shared === shared) updateNav { if (it.pick?.shared === shared) it.copy(pick = null) else it }
    }

    /**
     * [shared] in [room], which opened for it: the text behind what is typed there, or the files in the
     * "Send files" sheet with the text as their message. Nothing is sent. The room left before: it goes.
     */
    private fun handOver(room: OpenRoom, shared: Shared) {
        scope.launch {
            val taken = whileOn(room) {
                val session = roomSession(room)
                session.draftRead.first { it }
                if (shared.files.isNotEmpty()) {
                    val max = session.timeline.first { it != null }!!.header.uploadMaxBytes?.toSafeLong()
                    if (session.sheet.add(shared.files, max) > 0) return@whileOn false
                }
                shared.text?.let { if (shared.files.isEmpty() || !session.sheet.addText(it)) shareText(session, it) }
                true
            }
            if (taken != true) shared.end()
        }
    }

    private fun shareText(session: RoomSession, text: String) {
        // Out of sight behind the edit.
        if (session.composer.share(text)) post(text("mobile.share_in.after_edit"))
    }

    /** [session] is about to close: files that wait in its "Send files" sheet go with it, which is said where another room takes its place. */
    private fun sayFilesLeft(session: RoomSession) {
        if (!session.sheet.holdsFiles) return
        val nav = navFlow.value
        val replaced = nav.opening != null || nav.room != null && nav.room != session.key || session.thread != null && nav.thread != null && nav.thread != session.thread
        if (replaced) post(text("mobile.send_files.left"))
    }

    // Showing a message where it lives

    private val showSteps = object : ShowSteps {
        override fun onScreen(): OpenRoom? = navFlow.value.room

        override suspend fun open(serverId: String, target: AppTarget, title: String): OpenRoom? {
            if (target is AppTarget.Room) {
                val room = OpenRoom(serverId, target.rid)
                if (ScreenRules.stacked(navFlow.value, room)) {
                    updateNav { ScreenRules.front(it, room, ::written) }
                    return room.takeIf { navFlow.value.room == it }
                }
            }
            startOpen(serverId, target, title, over = true) ?: return null
            // Until this target's open leaves the screen (its Retry opens the same target again).
            val nav = navFlow.first { n -> n.opening?.let { it.serverId == serverId && it.target == target } != true }
            val rid = lastOpened?.takeIf { (o, _) -> o.serverId == serverId && o.target == target }?.second ?: return null
            return OpenRoom(serverId, rid).takeIf { nav.room == it }
        }

        override suspend fun locate(room: OpenRoom, messageId: String): MessagePlace =
            whileOn(room) { sessionFlow.first { it?.key == room }!!.locate(messageId) }
                ?: throw CancellationException("the room left the screen")

        override suspend fun reveal(room: OpenRoom, threadId: String?, messageId: String, tsMs: Long?) {
            whileOn(room) {
                val shown = ScreenRules.thread(navFlow.value)?.let { it.room == room && it.tmid == threadId } ?: false
                // Switched off on the server, no thread opens: its reply is looked for in the room.
                if (threadId == null || !shown && !sessionFlow.first { it?.key == room }!!.hasThreads()) {
                    // The room's own timeline: a thread or the thread list over it gives way, and the
                    // search goes behind it (Back from the room brings it back).
                    updateNav { if (it.room == room) ScreenRules.searchBehind(ScreenRules.uncovered(it).copy(thread = null, threadList = null)) else it }
                    sessionFlow.first { it?.key == room }!!.show(messageId, tsMs, replyIn = threadId)
                } else {
                    // A thread of the room on screen opens over it: Back returns to the room.
                    if (!shown) openThread(room, threadId, ThreadFocus.None, threadId)
                    updateNav { if (it.room == room) ScreenRules.uncovered(it) else it }
                    threadSessionFlow.first { it?.key == room && it.thread?.tmid == threadId }!!.show(messageId, tsMs)
                }
            }
        }

        override fun post(text: LocalizedText) = this@AppCore.post(text)
    }

    private val showChain = ShowChain(showSteps, log)

    /**
     * Shows message [messageId] where it lives ([ShowChain]): in the room of [where] (opened over
     * the room on screen when it is another), in its thread when it is a reply. [place]: its
     * thread and time when known (a search hit's); null asks `Room.locate`. [quote]: a quote's
     * message (its own sentence when not found). A newer call replaces a chain still running;
     * leaving the room ends it.
     */
    fun showMessage(where: ShowRoom, messageId: String, place: MessagePlace? = null, quote: Boolean = false): Job {
        endReopen()
        val job = scope.launch(start = CoroutineStart.LAZY) { showChain.run(where, messageId, place, quote) }
        synchronized(showLock) {
            showJob?.cancel()
            showJob = job
        }
        job.start()
        return job
    }

    /**
     * A tap on a quote of message [rowId] shown by [session] (a room's or a thread's), quoting
     * [quotedId]: where the quoted message lives is asked of that handle first ([ShowChain.quote]).
     * A newer chain replaces it.
     */
    fun showQuote(session: RoomSession, rowId: String, quotedId: String): Job {
        endReopen()
        val job = scope.launch(start = CoroutineStart.LAZY) {
            showChain.quote(session.key, quotedId) { session.withHandle { it.quoteTarget(rowId, quotedId) } }
        }
        synchronized(showLock) {
            showJob?.cancel()
            showJob = job
        }
        job.start()
        return job
    }

    private val linkTaps = LinkTaps(
        scope,
        target = { serverId, url -> entry(serverId)?.account?.linkTarget(url) },
        show = { serverId, found -> showMessage(ShowRoom.Target(serverId, found.target.app()), found.messageId).join() },
        log = log,
    )

    /**
     * A tap on link [url] in a message of [serverId] ([LinkTaps]): a link to a message of the
     * server shows it in the app; [browser] opens any other (called on a background thread).
     */
    fun tapLink(serverId: String, url: String, browser: () -> Unit) {
        linkTaps.tap(serverId, url, browser)
    }

    /** [block], cancelled when [room] is no longer the room on screen; null then. */
    private suspend fun <T : Any> whileOn(room: OpenRoom, block: suspend () -> T): T? {
        var result: T? = null
        coroutineScope {
            val work = launch { result = block() }
            val watch = launch {
                navFlow.first { it.room != room }
                work.cancel()
            }
            work.invokeOnCompletion { watch.cancel() }
        }
        return result
    }

    /** Retry on the failure of [opening]: the same target opened again (a new screen of its own). */
    fun retryOpening(opening: OpenTarget) {
        val again = opening.copy(id = ids.getAndIncrement(), again = true)
        updateNav { if (it.opening == opening) it.copy(opening = again) else it }
    }

    /** The signed-in user's user name of [entry], as the room's session knows it. */
    private fun me(entry: AccountEntry): String? = entry.timedFlow.value.snapshot.me?.username ?: entry.info.username

    /** The signed-in user's user name of [serverId] (the people picker leaves it out). */
    fun me(serverId: String): String? = entry(serverId)?.let(::me)

    /** Ends the open of the target left, starts the one of [opening]. */
    private fun switchOpening(opening: OpenTarget?) {
        val old = targetSessionFlow.value
        if (old?.opening == opening) return
        targetSessionFlow.value = null
        old?.close()
        if (opening == null) return
        val sessionScope = CoroutineScope(scope.coroutineContext + SupervisorJob(scope.coroutineContext[Job]))
        val session = TargetSession(
            opening,
            sessionScope,
            open = { target, observer ->
                val account = entry(opening.serverId)?.account ?: throw FfiException.UnknownServer()
                val pick = opening.pick
                if (pick == null) startCalls.openTarget(account, target, observer) else startCalls.openTargetFor(account, target, pick.rooms, observer)
            },
            log = log,
        )
        targetSessionFlow.value = session
        session.start()
        sessionScope.launch {
            val opened = session.state.first { it is TargetState.Opened } as TargetState.Opened
            // The room's screen takes over (and the handle: switchRoom) while this is still on
            // screen; a room of the stack comes to the front (its own session, this handle goes).
            lastOpened = opening to opened.rid
            // The message picked for it waits in its composer before the room shows.
            val pick = opening.pick?.takeIf { navFlow.value.opening == opening }
            pick?.quote?.let { if (!composer(OpenRoom(opening.serverId, opened.rid)).addQuote(it)) post(SendText.quoteLimit()) }
            val shared = pick?.shared?.takeIf { shareNow.compareAndSet(it, null) }
            updateNav { ScreenRules.opened(it, opening, opened.rid, ::written) }
            shared?.let { handOver(OpenRoom(opening.serverId, opened.rid), it) }
            // Left meanwhile: the handle goes (nobody took it).
            if (targetSessionFlow.value !== session) session.close()
        }
    }

    /** Whether the room session of [room] was opened from a target and is still open (it shows without a list row). */
    fun fromTarget(room: OpenRoom): Boolean =
        sessionFlow.value?.takeIf { it.key == room }?.let { it.fromTarget && it.phase.value !is RoomPhase.Closed } == true

    /** The navigation to keep in the activity's saved state: a preview on screen is not restored. */
    fun savedNav(): SavedNav {
        val nav = navFlow.value
        val preview = nav.room?.let { room -> sessionFlow.value?.takeIf { it.key == room }?.preview } == true
        val previews = synchronized(keptSessions) { keptSessions.filterValues { it.preview }.keys.toSet() }
        val form = (newFlow.value as? NewScreen.Room)?.takeIf { it.key == nav.create }?.form?.fields()
        // Words that wait because it is not known whether their room is encrypted are not written out.
        val texts = synchronized(searchModels) { searchModels.mapValues { e -> e.value.state.value.let { if (it.block == null) it.text else "" } } }
        val searchText = nav.search?.room?.let(texts::get)
        val allText = searchAll.value?.takeIf { it.serverId == nav.searchAll }?.state?.value?.text
        val edits = nav.panels?.takeIf { it.top == PanelKind.EDIT }?.let { settingsForm(it.room)?.edits() }
        val discussion = PanelRules.top(nav)?.let { panelFlow.value[it] as? DiscussionForm }?.fields()
        val words = nav.below.asReversed().mapNotNull { l -> l.panels?.let { p -> (panelFlow.value[PanelRules.top(p)] as? FormModel)?.unsaved() }?.let { l.room to it } }
        // One that is still to open again after an earlier death is kept.
        fun picture() = nav.media?.takeIf { it.kind == MediaKind.PICTURE }?.let(::savedPicture) ?: reopening?.takeIf { ScreenRules.sameScreen(it.second, nav) }?.first
        return SavedNav.of(nav, threadListQuery(), preview, form, previews, searchText, texts, allText, edits, picture(), discussion, KeptForms.fitting(words)).let { it.copy(user = it.owned?.let(::draftsOwner), formUser = it.create?.serverId?.let(::draftsOwner)) }
    }

    // Searching a room's messages

    /** Opens the search of [room]'s messages over its screen (the one behind a shown hit as it was). */
    fun openMessageSearch(room: OpenRoom) = updateNav { ScreenRules.openSearch(it, room) }

    /**
     * Shows search [hit] of [room] where it lives ([showMessage] with its thread and time, no
     * `locate`): a hit of the room in the room, the search behind it; a thread's reply in its
     * thread over the search. Back returns to the search as it was.
     */
    fun openSearchHit(room: OpenRoom, hit: SearchHit): Job =
        showMessage(ShowRoom.Id(room), hit.messageId, MessagePlace(hit.threadId, hit.tsMs))

    /**
     * Ends the searches no longer on the stack ([live]), keeps the others (a room under another
     * keeps its search as it was), shows the one of the room on screen ([room]), started anew
     * when it has none.
     */
    private fun switchMessageSearch(live: Set<OpenRoom>, room: OpenRoom?) {
        val gone = synchronized(searchModels) {
            searchStart.keys.retainAll(live)
            searchModels.keys.filter { it !in live }.mapNotNull { searchModels.remove(it) }
        }
        if (messageSearchFlow.value?.key != room) messageSearchFlow.value = null
        gone.forEach { it.close() }
        if (room == null) return
        synchronized(searchModels) { searchModels[room] }?.let {
            messageSearchFlow.value = it
            return
        }
        val start = synchronized(searchModels) { searchStart.remove(room) }.orEmpty()
        val modelScope = CoroutineScope(scope.coroutineContext + SupervisorJob(scope.coroutineContext[Job]))
        val front = { navFlow.value.search?.takeIf { it.room == room }?.front != false }
        val model = MessageSearch(
            room,
            modelScope,
            messageSearchPauseMs,
            // The room's own session holds the handle the search is asked of.
            load = { text, offset -> sessionFlow.first { it?.key == room }!!.search(text, offset) },
            log = log,
            start = start,
            // A restored search behind its room asks only once it comes to the front.
            front = front(),
        )
        modelScope.launch { searchBlocks(room).collect(model::block) }
        synchronized(searchModels) { searchModels[room] = model }
        messageSearchFlow.value = model
        // In front meanwhile (before the collector of the front could find the model).
        if (front()) model.toFront()
    }

    // The room's details and the screens over them

    /** Opens the details of [room] over its screen (the room's top bar). */
    fun openDetails(room: OpenRoom) = updateNav { ScreenRules.openDetails(it, room) }

    /** Opens [kind] over the details of [room] on screen (an entry of the details). */
    fun openPanel(room: OpenRoom, kind: PanelKind) = updateNav { ScreenRules.openPanel(it, room, kind) }

    /**
     * Shows message [hit] of a list over [room] (pinned, starred, mentions) where it lives, as a
     * search hit: the room with the list behind it, or its thread over the list. Back returns to
     * the list as it was.
     */
    fun openListHit(room: OpenRoom, hit: SearchHit): Job = openSearchHit(room, hit)

    /** Ends the models of the screens left ([live]: those on the navigation), starts the new ones. */
    private fun switchPanels(live: Set<PanelKey>) {
        val (gone, start, words) = synchronized(panelFlow) {
            val now = panelFlow.value
            val gone = now.filterKeys { it !in live }
            // Before a sign-out can come between: it drops the words of the forms still here ([dropForms]).
            val words = gone.mapNotNull { (key, model) -> (model as? FormModel)?.unsaved()?.let { key to it } }.toMap()
            words.forEach(keptForms::put)
            val start = live.filter { it !in now }
            panelFlow.value = now.filterKeys { it in live }
            Triple(gone, start, words)
        }
        for ((key, model) in gone) {
            model.close()
            // Started or saved while it closed.
            if (model is FormModel && model.unsaved() == null) words[key]?.let { keptForms.forget(key, it) }
        }
        val partners = synchronized(partnerCards) {
            partnerCards.keys.filter { PanelKey(it, PanelKind.DETAILS) !in live }.mapNotNull { partnerCards.remove(it) }
        }
        partners.forEach { it.close() }
        for (key in start) {
            val drops = synchronized(panelFlow) { formDrops[key.room.serverId] }
            val model = newPanel(key) ?: continue
            val kept = synchronized(panelFlow) {
                // The words it took from [keptForms] went meanwhile, with their person.
                if (formDrops[key.room.serverId] != drops) (model as? FormModel)?.dropWords()
                // Left again meanwhile: not kept.
                if (key in PanelRules.liveKeys(navFlow.value) && key !in panelFlow.value) {
                    panelFlow.value = panelFlow.value + (key to model)
                    true
                } else {
                    (model as? FormModel)?.unsaved()?.let { keptForms.put(key, it) }
                    false
                }
            }
            if (!kept) {
                model.close()
            } else if (PanelRules.frontKey(navFlow.value) == key) panelToFront(key)
        }
    }

    /** The screen [key] came to the front: what could not be read behind another screen, or was not asked yet, is asked now. */
    private fun panelToFront(key: PanelKey) {
        when (val model = panelFlow.value[key]) {
            is Pager<*> -> model.toFront()
            is DiscussionForm -> model.toFront()
            else -> {}
        }
    }

    /** Why words typed to search [room] are not asked, as its header says it; nothing while its session is not on screen. */
    private fun searchBlocks(room: OpenRoom): Flow<SearchBlock?> = sessionFlow
        .flatMapLatest { s -> if (s?.key == room) s.timeline.mapNotNull(SearchBlockRules::of) else emptyFlow() }
        .map { it.why }
        .distinctUntilChanged()

    /** The room's session, once it is on screen ([room] under another waits until it is back). */
    private suspend fun roomSession(room: OpenRoom): RoomSession = sessionFlow.first { it?.key == room }!!

    /** A new model for the screen [key]; null for one this version has no model of. */
    private fun newPanel(key: PanelKey): PanelModel? {
        val room = key.room
        val modelScope = CoroutineScope(scope.coroutineContext + SupervisorJob(scope.coroutineContext[Job]))
        // Every list asks only once in front ([panelToFront]): one restored under another screen waits.
        DetailsRules.listKind(key.kind)?.let { kind ->
            return MessageList(room, modelScope, { offset -> roomSession(room).withHandle { it.messageList(kind, offset) } }, log, front = false)
        }
        return when (key.kind) {
            PanelKind.DETAILS -> RoomDetailsModel(
                room,
                modelScope,
                digests = sessionFlow.flatMapLatest { s -> if (s?.key == room) s.timeline.map { it?.header?.detailsDigest } else emptyFlow() },
                read = { roomSession(room).withHandle { it.details() } },
                act = { action -> roomAction(room, action) { roomSession(room).withHandle(it) } },
                post = { postFor(room, it) },
                done = { action -> roomActionDone(room, action) },
                log = log,
                actionScope = scope,
                gate = roomActions,
                notifyGate = notifyGate,
                save = { turn -> saveNotifications(room, turn) },
            )
            PanelKind.FILES -> RoomFiles(
                room,
                modelScope,
                messageSearchPauseMs,
                { query -> roomSession(room).withHandle { it.files(query) } },
                log,
                front = false,
            ).also { files -> modelScope.launch { searchBlocks(room).collect(files::block) } }
            PanelKind.MEMBERS -> Members(
                room,
                modelScope,
                messageSearchPauseMs,
                { query -> roomSession(room).withHandle { it.members(query) } },
                log,
                front = false,
            )
            PanelKind.ADD_PEOPLE -> entry(room.serverId)?.let { entry ->
                AddPeopleModel(
                    room,
                    modelScope,
                    searchPauseMs,
                    { text -> entry.account.find(text) },
                    log,
                    me = { me(entry) },
                    // A write: on the room's handle as it is at the tap, run to its end in the app's scope.
                    invite = { names -> (liveHandle(room) ?: throw FfiException.UnknownRoom()).invite(names) },
                    actionScope = scope,
                    post = { postFor(room, it) },
                    membersChanged = { (panelFlow.value[PanelKey(room, PanelKind.MEMBERS)] as? Pager<*>)?.refresh() },
                )
            }
            PanelKind.EDIT -> {
                val start = keptForms.take(key) as? SettingsEdits ?: SettingsEdits()
                RoomSettingsForm(
                    room,
                    modelScope,
                    read = { roomSession(room).withHandle { it.settings() } },
                    // After a save: the handle as it is (no request; a room gone answers `UnknownRoom`).
                    readNow = { (liveHandle(room) ?: throw FfiException.UnknownRoom()).settings() },
                    // A write: on the room's handle as it is at the tap, run to its end in the app's scope.
                    save = { changes -> (liveHandle(room) ?: throw FfiException.UnknownRoom()).saveSettings(changes) },
                    log = log,
                    actionScope = scope,
                    post = { postFor(room, it) },
                    start = start,
                    seen = { onDisplay(key) },
                    savedLeft = { sent -> keptForms.forget(key, sent) },
                ).also { form ->
                    // Saved: the form closes (the details show the room as it is now).
                    modelScope.launch {
                        form.state.first { it.saved }
                        updateNav { ScreenRules.closePanel(it, room, PanelKind.EDIT) }
                    }
                }
            }
            PanelKind.DISCUSSIONS -> Discussions(
                room,
                modelScope,
                messageSearchPauseMs,
                { query -> roomSession(room).withHandle { it.discussions(query) } },
                log,
                front = false,
            )
            PanelKind.CHANNELS -> TeamChannels(
                room,
                modelScope,
                messageSearchPauseMs,
                { query -> roomSession(room).withHandle { it.teamChannels(query) } },
                log,
                front = false,
            )
            PanelKind.START_DISCUSSION -> {
                val start = keptForms.take(key) as? DiscussionFields
                // Restored after a process death, the form is there before its account.
                val find: suspend (String) -> FindResults = { text -> (entry(room.serverId) ?: throw FfiException.NotConnected()).account.find(text) }
                val people = PeoplePicker(modelScope, searchPauseMs, find, log, NewRules.MAX_MEMBERS, start?.members.orEmpty()) { me(room.serverId) }
                DiscussionForm(
                    room,
                    key.about,
                    modelScope,
                    people,
                    read = { roomSession(room).withHandle { it.discussionDraft(key.about) } },
                    loaded = {
                        val entry = accountsFlow.mapNotNull { list -> list.firstOrNull { it.serverId == room.serverId } }.first()
                        combine(entry.timedFlow, entry.viewFlow) { t, view -> t.snapshot.phase == AccountPhase.SignedIn && view.loaded }.first { it }
                    },
                    // A write: on the room's handle as it is at the tap, run to its end in the app's scope.
                    make = { new -> (liveHandle(room) ?: throw FfiException.UnknownRoom()).createDiscussion(new) },
                    log = log,
                    actionScope = scope,
                    post = { postFor(room, it) },
                    keep = { rid, words, left -> keepWords(OpenRoom(room.serverId, rid), words, left) },
                    started = { rid, name -> discussionStarted(key, rid, name) },
                    changed = { (panelFlow.value[PanelKey(room, PanelKind.DISCUSSIONS)] as? Pager<*>)?.refresh() },
                    start = start,
                    made = { fields -> keptForms.forget(key, fields) },
                    seen = { onDisplay(key) },
                )
            }
            // The notification settings are part of the details: their model is the details'.
            PanelKind.PINNED, PanelKind.STARRED, PanelKind.MENTIONS, PanelKind.NOTIFICATIONS -> null
        }
    }

    /** Opens the form of a new discussion about message [id] of [room], whose menu was open. */
    fun startDiscussion(room: OpenRoom, id: String) = updateNav { ScreenRules.startDiscussion(it, room, id) }

    /** Opens the discussion or the team's room [rid] over [room], whose list, message or details named it ([name]); Back returns there. */
    fun openFrom(room: OpenRoom, rid: String, name: String) = openTarget(room.serverId, AppTarget.Room(rid), name, over = true)

    /** The discussion of the form [form] is there: the form closes and, where it was on screen, the discussion [rid] opens over what is under it. */
    private fun discussionStarted(form: PanelKey, rid: String, name: String) {
        val seen = onDisplay(form)
        updateNav { ScreenRules.closePanel(it, form.room, PanelKind.START_DISCUSSION) }
        if (seen) openFrom(form.room, rid, name)
    }

    /** Whether the person looks at the screen [key], nothing over it. */
    private fun onDisplay(key: PanelKey): Boolean = signedIn(key.room.serverId) &&
        navFlow.value.let { ScreenRules.showsRoom(it, accounts.value.map { a -> a.serverId }, key.room) && PanelRules.frontKey(it) == key }

    /** Whether the form [key] has words of the person's; one whose model is still to come counts. */
    private fun written(key: PanelKey): Boolean = (panelFlow.value[key] as? FormModel)?.let { it.unsaved() != null } ?: true

    /** The settings form of [room] on the navigation, null when none is. */
    private fun settingsForm(room: OpenRoom): RoomSettingsForm? = panelFlow.value[PanelKey(room, PanelKind.EDIT)] as? RoomSettingsForm

    /** The words of the forms over [serverId]'s rooms go with its session. */
    private fun dropForms(serverId: String): Unit = synchronized(panelFlow) {
        panelFlow.value.forEach { (key, model) -> if (key.room.serverId == serverId) (model as? FormModel)?.dropWords() }
        keptForms.drop(serverId)
        formDrops.merge(serverId, 1, Int::plus)
    }

    /** Whether a form over a room of [serverId], open or closed, has words that nothing else holds. */
    private fun formsHeld(serverId: String): Boolean = synchronized(panelFlow) {
        keptForms.holds(serverId) || panelFlow.value.any { (key, model) -> key.room.serverId == serverId && (model as? FormModel)?.unsaved() != null }
    }

    /**
     * The answer to the question of the form on [screen] ([FormModel.holdLeave]): the words go and the
     * form closes, or the form stays as it was.
     */
    fun answerDiscard(screen: Screen.Panel, discard: Boolean) {
        val form = panelFlow.value[screen.key] as? FormModel ?: return
        if (form.answerDiscard(discard)) back(screen)
    }

    /** The session of [room] open now: on screen, its thread's, or kept under another room; null when none is. */
    private fun liveSession(room: OpenRoom): RoomSession? =
        sessionFlow.value?.takeIf { it.key == room }
            ?: threadSessionFlow.value?.takeIf { it.key == room }
            ?: synchronized(keptSessions) { keptSessions[room] }

    /**
     * The handle of [room] as it is now (a write the user started from a screen over the room
     * runs on it, in the app's scope: the room's screens closing meanwhile does not stop it, as a
     * slash command's run); null when the room is not open.
     */
    private fun liveHandle(room: OpenRoom): RoomHandle? = liveSession(room)?.liveHandle()

    /** The header of [room] open now (its name and kind for the card's questions); null when it is not open. */
    fun roomHeader(room: OpenRoom): io.github.sokolcloud.rustket.ffi.RoomHeader? = liveSession(room)?.timeline?.value?.header

    /**
     * Opens the invite link's sheet of [room] over the screen on display: the link is asked at once
     * (a tap: `Room.invite_link`); nothing while that room's sheet is open or asking (a double tap).
     */
    fun openInviteLink(room: OpenRoom) {
        if (inviteLinkFlow.value?.key == room) return
        val modelScope = CoroutineScope(scope.coroutineContext + SupervisorJob(scope.coroutineContext[Job]))
        val model = InviteLinkModel(room, modelScope, { (liveHandle(room) ?: throw FfiException.UnknownRoom()).inviteLink() }, log, over = navFlow.value)
        inviteLinkFlow.getAndUpdate { model }?.close()
    }

    /** Closes the invite link's sheet: the link is dropped. */
    fun closeInviteLink() {
        inviteLinkFlow.value?.let(::closeInviteLink)
    }

    private fun closeInviteLink(model: InviteLinkModel) {
        if (inviteLinkFlow.compareAndSet(model, null)) model.close()
    }

    /**
     * Carries out [action] of [room] on a handle ([on]); a room being left or deleted says so
     * itself when it ends, also from the room list's sheet: the room may be open beside the list. A delete whose outcome is not known may still end the room a moment
     * later: as after a slash command's `Ok`, an end within [RoomSession.COMMAND_END_MS] is the
     * delete's own and says nothing either (the screens close as after one that answered).
     */
    private suspend fun roomAction(room: OpenRoom, action: RoomAction, on: suspend (suspend (RoomHandle) -> Unit) -> Unit) {
        val track = action == RoomAction.LEAVE || action == RoomAction.DELETE
        val session = if (track) liveSession(room) else null
        if (track) beginLeave(room)
        try {
            on { h ->
                when (action) {
                    RoomAction.FAVORITE -> h.setFavorite(true)
                    RoomAction.UNFAVORITE -> h.setFavorite(false)
                    RoomAction.HIDE -> h.hide()
                    RoomAction.LEAVE -> h.leave()
                    RoomAction.ARCHIVE -> h.setArchived(true)
                    RoomAction.UNARCHIVE -> h.setArchived(false)
                    RoomAction.DELETE -> h.delete()
                    RoomAction.ENABLE_ENCRYPTION -> h.setEncrypted(true)
                    RoomAction.DISABLE_ENCRYPTION -> h.setEncrypted(false)
                    RoomAction.RESET_ROOM_KEY -> h.resetEncryptionKey()
                }
            }
        } catch (e: Throwable) {
            val unknown = action == RoomAction.DELETE && e !is CancellationException && DetailsRules.unknownOutcome(e)
            if (unknown && session != null) {
                val ended = withTimeoutOrNull(RoomSession.COMMAND_END_MS) { session.phase.first { it is RoomPhase.Closed } } != null
                if (ended) roomActionDone(room, action)
            }
            if (unknown && session == null) endUnknown(room) else if (track) endLeave(room)
            throw e
        }
    }

    /**
     * Saves a change of [room]'s notification settings in its [turn] and reads the details after
     * it (null: nothing left to send, or they could not be read), on a handle opened for it alone:
     * the screens of the room closing meanwhile do not take a waiting change with them.
     */
    private suspend fun saveNotifications(room: OpenRoom, turn: suspend () -> RoomNotificationsChanges?): RoomDetails? {
        val entry = entry(room.serverId) ?: throw FfiException.NotSignedIn()
        val handle = startCalls.openRoom(entry.account, room.rid, io.github.sokolcloud.rustket.RoomFlows())
        try {
            val changes = turn() ?: return null
            handle.saveNotifications(changes)
            return try {
                handle.details()
            } catch (e: FfiException) {
                log("room details failed: ${e.javaClass.simpleName}")
                null
            }
        } finally {
            handle.detach()
        }
    }

    /**
     * [words] that a new discussion [room] does not have come into its composer. [left]: nobody
     * opens it now, so the core keeps them as its draft at once (the list's mark, the end of the
     * process), on a handle opened for it alone. Not once the account was signed out meanwhile:
     * what was typed there went with it.
     */
    private fun keepWords(room: OpenRoom, words: String, left: Boolean) {
        if (!signedIn(room.serverId)) return
        val composer = composer(room)
        composer.add(words)
        val entry = entry(room.serverId)?.takeIf { left } ?: return
        scope.launch {
            try {
                val handle = startCalls.openRoom(entry.account, room.rid, io.github.sokolcloud.rustket.RoomFlows())
                try {
                    composer.kept(handle.draft())
                    val text = composer.state.value.draftText
                    if (text.isNotEmpty()) {
                        composer.told(text)
                        handle.setDraft(text)
                    }
                } finally {
                    handle.detach()
                }
            } catch (e: FfiException) {
                log("draft not kept: ${e.javaClass.simpleName}")
            }
        }
    }

    /**
     * The facade carried out [action] of [room]: a hidden, left or deleted room's screens close (the
     * room under it on the stack shows, else the room list; after a leave or a delete the facade
     * ends its handles too), the room list's sheet of it closes; the room's end is no longer one's own leave.
     * Nothing on screen changes when the account was signed out meanwhile (its rooms are gone).
     */
    private fun roomActionDone(room: OpenRoom, action: RoomAction) {
        if (action != RoomAction.HIDE && action != RoomAction.LEAVE && action != RoomAction.DELETE) return
        val shown = signedIn(room.serverId)
        // In one step for [endSaid]: an end of the room handled before it was not said as a
        // removal, one after the screens closed (the user back in the room) is.
        synchronized(leaving) {
            if (shown) updateNav { if (ScreenRules.stacked(it, room)) ScreenRules.dropRoom(it, room) else it }
            leaving -= room
        }
        if (action != RoomAction.HIDE) endLost(room, byUser = true)
        if (shown) roomSheetFlow.value?.takeIf { it.key == room }?.let { closeRoomSheet() }
    }

    /** The user begins to end [room] here: neither its end nor what goes with it is said. */
    private fun beginLeave(room: OpenRoom) {
        entry(room.serverId)?.lost?.begin(room.rid)
        synchronized(leaving) { leaving += room }
    }

    /** The act of [beginLeave] did not end [room]. */
    private fun endLeave(room: OpenRoom) {
        synchronized(leaving) { leaving -= room }
        endLost(room, byUser = false)
    }

    /** As [endLeave] after a delete of [room], not open here, whose outcome is not known: what goes with the room a moment later went by it. */
    private fun endUnknown(room: OpenRoom) {
        synchronized(leaving) { leaving -= room }
        val lost = entry(room.serverId)?.lost ?: return
        scope.launch { endLost(room, byUser = lost.awaitHeld(room.rid, RoomSession.COMMAND_END_MS)) }
    }

    /** What went with [room] is said, or never, now that the act is over. */
    private fun endLost(room: OpenRoom, byUser: Boolean) {
        val lost = entry(room.serverId)?.lost ?: return
        lost.end(room.rid, byUser)
        scope.launch { lost.look() }
    }

    /**
     * Whether the end of [room] is to be said: the room is on screen and the user is not leaving it. Read
     * only: the leave's own end removes the mark ([roomActionDone]), whichever comes first.
     */
    private fun endSaid(room: OpenRoom): Boolean = synchronized(leaving) { navFlow.value.room == room && room !in leaving }

    /**
     * A command of [room] runs: marked as a leave is, so that the room's end it brings (`/leave`)
     * is not said as a room that went away; a command that ended the room ends as Leave does
     * ([roomActionDone]), any other answer only clears the mark.
     */
    private fun commandMark(room: OpenRoom) = object : CommandMark {
        override fun begin() = beginLeave(room)

        override fun end(endedRoom: Boolean) {
            if (endedRoom) roomActionDone(room, RoomAction.LEAVE) else endLeave(room)
        }
    }

    /** Signed in, also while the app is in the background (an action may end there). */
    private fun signedIn(serverId: String): Boolean =
        entry(serverId)?.timed?.value?.snapshot?.phase.let { it == AccountPhase.SignedIn || it == AccountPhase.Suspended }

    /**
     * A sentence of an action of [room]: not once its account was signed out meanwhile. Said on
     * another screen than the room's (the room list, another room, another account), it names the
     * room as the app shows it (its session's header, else its row of the room list), or nothing
     * when the app holds no name for it.
     */
    private fun postFor(room: OpenRoom, text: LocalizedText) {
        if (!signedIn(room.serverId)) return
        val onRoom = ScreenRules.showsRoom(navFlow.value, accounts.value.map { it.serverId }, room)
        val name = if (onRoom) null else roomName(room)
        post(NoticeRules.forRoom(text, onRoom, name))
    }

    /** The name of [room] as the app shows it now; null when it holds none (never logged). */
    private fun roomName(room: OpenRoom): String? =
        roomHeader(room)?.name?.takeIf { it.isNotEmpty() }
            ?: entry(room.serverId)?.let { e -> e.viewFlow.value.row(room.rid) ?: e.openRowFlow.value?.takeIf { it.rid == room.rid } }?.name?.takeIf { it.isNotEmpty() }

    /**
     * The room list's sheet of the actions of [row] (a long press): the facade's word on what is
     * offered comes from `Room.details` on a handle opened for the sheet alone (the row's marks do
     * not say whether the server lets the user leave), detached when the sheet closes.
     */
    fun openRoomSheet(serverId: String, row: RoomRow) {
        val entry = entry(serverId) ?: return
        val room = OpenRoom(serverId, row.rid)
        closeRoomSheet()
        val sheetScope = CoroutineScope(scope.coroutineContext + SupervisorJob(scope.coroutineContext[Job]))
        val flows = io.github.sokolcloud.rustket.RoomFlows()
        // Opened again by Retry when it could not be opened.
        val handle = SheetHandle(sheetScope, { startCalls.openRoom(entry.account, row.rid, flows) }, log)
        val model = RoomDetailsModel(
            room,
            CoroutineScope(sheetScope.coroutineContext + SupervisorJob(sheetScope.coroutineContext[Job])),
            digests = flows.timeline.map { it?.header?.detailsDigest },
            read = { handle.get().details() },
            act = { action -> handle.use { h -> roomAction(room, action) { block -> block(h) } } },
            post = { postFor(room, it) },
            done = { action -> roomActionDone(room, action) },
            log = log,
            actionScope = scope,
            gate = roomActions,
            // The sheet covers the notices: a failure is its own line while it is open.
            failureInPlace = true,
            notifyGate = notifyGate,
            save = { turn -> saveNotifications(room, turn) },
        )
        val sheet = RoomSheet(room, row.name, model, handle)
        roomSheetFlow.value = sheet
        handle.start()
    }

    /** Closes the room list's sheet: its handle is detached (once an action under way on it has ended: it goes on and says how it ended). */
    fun closeRoomSheet() {
        val sheet = roomSheetFlow.value ?: return
        roomSheetFlow.compareAndSet(sheet, null)
        sheet.close()
    }

    // A user's card

    /**
     * Opens the card of [who] of [serverId] as a sheet over the screen on display ([rid]: the
     * room it was opened from, for the user's roles there); a card open before closes (its call
     * cancelled). Any change of the navigation closes it.
     */
    fun openCard(serverId: String, who: UserRef, rid: String?) {
        val entry = entry(serverId) ?: return
        val modelScope = CoroutineScope(scope.coroutineContext + SupervisorJob(scope.coroutineContext[Job]))
        val room = rid?.let { OpenRoom(serverId, it) }
        val model = UserCardModel(
            serverId,
            who,
            rid,
            modelScope,
            { w, r -> startCalls.userCard(entry.account, w, r) },
            log,
            over = navFlow.value,
            // A member's action, on a card opened from a room: on the room's handle as it is at
            // the tap, run to its end in the app's scope (closing the card does not stop it).
            act = room?.let { r -> { action, userId, username -> (liveHandle(r) ?: throw FfiException.UnknownRoom()).memberAction(userId, username, action) } },
            actionScope = scope,
            post = { t -> if (room != null) postFor(room, t) else if (signedIn(serverId)) post(t) },
            // Done or not known: the room's members list, if it is open, is read again (as after "Add users").
            membersChanged = { room?.let { r -> (panelFlow.value[PanelKey(r, PanelKind.MEMBERS)] as? Pager<*>)?.refresh() } },
            // The account's own steps: they need no handle of a room, nor a room.
            blockPerson = { userId, username, on -> blockPerson(entry.account, userId, username, rid, on) },
        )
        cardFlow.getAndUpdate { model }?.close()
    }

    /**
     * Opens the report sheet of [serverId] for [target] over the screen on display (a change of
     * the navigation closes it). Called only by the message menu's "Report" and "Report user" and
     * by the card's "Report user" ([reportFromCard]).
     */
    fun openReport(serverId: String, target: ReportTarget) {
        entry(serverId)?.report?.open(target, navFlow.value)
    }

    // Video calls

    private val callChoice = CallChoice()

    /** The joined call's address waiting for the activity: at most one, in memory only ([CallOpen]). */
    private val callOpenFlow = MutableStateFlow<CallOpen?>(null)

    /** A joined call's address to open; the activity takes it ([takeCall]) while it is resumed. */
    val callOpen: StateFlow<CallOpen?> = callOpenFlow.asStateFlow()
    private val callHintSaid = java.util.concurrent.atomic.AtomicBoolean()

    /** The start sheet of a call in [room] over the screen on display (the bar's button, the details' entry, a card's "Call again"). */
    fun openCall(room: OpenRoom) {
        val entry = entry(room.serverId) ?: return
        entry.calls.openSheet(room, roomName(room).orEmpty(), roomHeader(room)?.kind == RoomKind.Direct, navFlow.value)
    }

    /**
     * The taps that asked for a call, in any account: only the newest one's call opens. Its lock covers an
     * address leaving [callOpenFlow] and its tap being forgotten: between the two an older join's address
     * would be dropped for a tap that no longer counts.
     */
    private val callTaps = CallTaps(clock)

    /** Holds [open] for the activity in place of an older one, unless (false) a newer tap asked for another call. */
    private fun holdCall(open: CallOpen): Boolean = synchronized(callTaps) {
        if (!callTaps.newest(open.tap)) return false
        callOpenFlow.getAndUpdate { open }?.let { callTaps.forget(it.tap) }
        true
    }

    /**
     * The activity, resumed, takes [open] to open it now: null when it is no longer the one held
     * (taken, replaced, dropped at a sign-out) or a newer tap asked for another call, and with
     * its sentence when it is too old or its address is not one this app opens. What is not opened
     * stops counting ([CallTaps]).
     */
    fun takeCall(open: CallOpen): CallOpen? = synchronized(callTaps) {
        if (!callOpenFlow.compareAndSet(open, null)) return null
        if (!callTaps.newest(open.tap)) {
            callTaps.forget(open.tap)
            return null
        }
        val why = when {
            CallRules.expired(open, clock()) -> text("mobile.call.expired")
            !CallRules.opens(open.url) -> CallRules.refused(open)
            else -> return open
        }
        callTaps.forget(open.tap)
        postFor(open.room, why)
        null
    }

    /** No app on the device takes the address of [open]. */
    fun callNotOpened(open: CallOpen) {
        callTaps.forget(open.tap)
        postFor(open.room, CallRules.noApp(open))
    }

    /** Whether to say now that the server's own call page may ask for a sign-in: once per run of the app. */
    fun takeCallHint(): Boolean = callHintSaid.compareAndSet(false, true)

    /** Signed out or gone: its sheet, its joins and its waiting address go (the model first: no address comes after it). */
    private fun dropCalls(entry: AccountEntry) {
        entry.calls.signedOut()
        val open = callOpenFlow.value?.takeIf { it.room.serverId == entry.serverId } ?: return
        synchronized(callTaps) { if (callOpenFlow.compareAndSet(open, null)) callTaps.forget(open.tap) }
    }

    /** "Report user" on card [model]: the card's sheet closes (the report's outcome is said over the screen) and the report sheet opens. */
    fun reportFromCard(model: UserCardModel) {
        val s = model.state.value
        val card = s.card ?: return
        if (!model.canReport(s)) return
        if (cardFlow.value === model) closeCard(model)
        openReport(model.serverId, ReportRules.ofCard(card))
    }

    /** The report calls of [entry]: a message's on the handle of the timeline it was shown in, a user's on the account. */
    private fun reportCalls(entry: AccountEntry) = ReportCalls { target, description ->
        when (target) {
            is ReportTarget.Message -> reportHandle(target.room, target.thread).reportMessage(target.messageId, description)
            is ReportTarget.Author -> reportHandle(target.room, target.thread).reportAuthor(target.messageId, description)
            is ReportTarget.User -> reportUser(entry.account, target.userId, description)
        }
    }

    /** The handle of [room]'s timeline, or of its thread [thread], as it is now; `UnknownRoom` when it is not open. */
    private fun reportHandle(room: OpenRoom, thread: OpenThread?): RoomHandle {
        val session = if (thread != null) {
            threadSessionFlow.value?.takeIf { it.key == room && it.thread == thread }
        } else {
            sessionFlow.value?.takeIf { it.key == room } ?: synchronized(keptSessions) { keptSessions[room] }
        }
        return session?.liveHandle() ?: throw FfiException.UnknownRoom()
    }

    /** The facade's bound of a report's description, asked once (any thread: the facade's answer is fixed). */
    private fun reportBound(): Int = reportBoundCache ?: reportMax().also { reportBoundCache = it }

    @Volatile private var reportBoundCache: Int? = null

    /** Closes the card's sheet (its call cancelled). */
    fun closeCard() {
        cardFlow.value?.let(::closeCard)
    }

    private fun closeCard(model: UserCardModel) {
        if (cardFlow.compareAndSet(model, null)) model.close()
    }

    /**
     * A tap on a mention shown in [room] ([target], [label] as shown): a `@user` mention opens the
     * person's card; a room's opens the room over this one (Back returns here).
     */
    fun tapMention(room: OpenRoom, target: AppTarget, label: String) {
        val who = CardRules.ofMention(target)
        if (who != null) openCard(room.serverId, who, room.rid) else openTarget(room.serverId, target, label, over = true)
    }

    /**
     * The card of the partner of the one-to-one direct message [room] ([username]:
     * `RoomDetails.dm_username`), shown on its details: kept while they are on the navigation;
     * null when they are not.
     */
    fun partnerCard(room: OpenRoom, username: String): UserCardModel? {
        val entry = entry(room.serverId) ?: return null
        val (model, old) = synchronized(partnerCards) {
            if (PanelKey(room, PanelKind.DETAILS) !in panelFlow.value) return null
            val kept = partnerCards[room]
            if (kept != null && (kept.who as? UserRef.Username)?.username == username) return kept
            val modelScope = CoroutineScope(scope.coroutineContext + SupervisorJob(scope.coroutineContext[Job]))
            // Blocking only (`block`): the details offer no member's actions.
            val m = UserCardModel(
                room.serverId,
                CardRules.ofPartner(username),
                room.rid,
                modelScope,
                { w, r -> startCalls.userCard(entry.account, w, r) },
                log,
                act = { action, userId, name -> (liveHandle(room) ?: throw FfiException.UnknownRoom()).memberAction(userId, name, action) },
                actionScope = scope,
                post = { t -> postFor(room, t) },
                members = false,
            )
            partnerCards[room] = m
            m to kept
        }
        old?.close()
        return model
    }

    /**
     * "Message" on card [model]: the user's direct room (`direct_rid`) or a new one by user name
     * (`open_target`), opened over what is on screen (Back returns to it as it was); the room on
     * screen itself shows in front of its details. Nothing on one's own card or where the user
     * cannot write.
     */
    fun messageFrom(model: UserCardModel) {
        val card = model.state.value.card ?: return
        val action = CardRules.action(card) ?: return
        if (cardFlow.value === model) closeCard(model)
        val serverId = model.serverId
        val title = card.name.ifEmpty { card.username }
        when (action) {
            is CardAction.Room -> {
                val room = OpenRoom(serverId, action.rid)
                if (navFlow.value.room == room) {
                    updateNav { if (it.room == room) ScreenRules.searchBehind(it.copy(thread = null, threadList = null)) else it }
                } else {
                    openTarget(serverId, AppTarget.Room(action.rid), title, over = true)
                }
            }
            is CardAction.User -> openTarget(serverId, AppTarget.User(action.username), title, over = true)
        }
    }

    /** Opens the directory of [serverId] over its room list. */
    fun openDirectory(serverId: String) {
        entry(serverId) ?: return
        dropRoomRequest()
        updateNav { ScreenRules.fromList(it).copy(selected = serverId, directory = serverId, accountScreen = null, searchAll = null) }
    }

    // Searching every room's messages

    /** Opens the search of every room of [serverId] over its room list, with [text] in its field and asked (the room list's search). */
    fun openSearchAll(serverId: String, text: String) {
        entry(serverId) ?: return
        dropRoomRequest()
        searchAllHolder.startWith(serverId, text)
        updateNav { ScreenRules.fromList(it).copy(selected = serverId, searchAll = serverId, directory = null, accountScreen = null) }
    }

    /** The model of the search of every room of [serverId] ([SearchAllHolder]); its connection follows the account's. */
    private fun makeSearchAll(serverId: String, start: String): SearchAll? {
        val entry = entry(serverId) ?: return null
        val modelScope = CoroutineScope(scope.coroutineContext + SupervisorJob(scope.coroutineContext[Job]))
        val model = SearchAll(serverId, modelScope, { observer -> FfiAllRoomsHandle(entry.account.openMessageSearch(observer)) }, log, start)
        modelScope.launch {
            entry.timedFlow.map { t ->
                val s = t.snapshot
                val online = StatusText.online(s)
                online to (if (online) null else StatusText.connection(s.phase, s.connection, 0).text)
            }.distinctUntilChanged().collect { (online, line) -> model.connection(online, line) }
        }
        modelScope.launch {
            // The account signed out (`on_closed(SignedOut)`): the screen is left.
            model.left.first { it }
            updateNav { if (it.searchAll == serverId) it.copy(searchAll = null) else it }
        }
        return model
    }

    /**
     * Shows [hit] of room [rid] of [serverId] where it lives: the room (or its thread) opened over
     * the search ([title], the room's name, on "Opening…"), Back returns to it.
     */
    fun openAllHit(serverId: String, rid: String, hit: SearchHit, title: String = ""): Job =
        showMessage(ShowRoom.Id(OpenRoom(serverId, rid), title), hit.messageId, MessagePlace(hit.threadId, hit.tsMs))

    /** Opens room [rid] of [serverId] over the search of every room ([title] on "Opening…"), at no message. */
    fun openAllRoom(serverId: String, rid: String, title: String) = openTarget(serverId, AppTarget.Room(rid), title)

    /**
     * "More in this room": room [rid] of [serverId] opened over the search of every room, then its
     * own search over it with [text] (asked after the search's pause). A newer chain replaces it.
     */
    fun openRoomSearch(serverId: String, rid: String, text: String): Job {
        val job = scope.launch(start = CoroutineStart.LAZY) {
            val room = showSteps.open(serverId, AppTarget.Room(rid)) ?: return@launch
            // The text its search starts with, as a restored one's.
            synchronized(searchModels) { searchStart[room] = text }
            updateNav { ScreenRules.openSearch(it, room) }
        }
        synchronized(showLock) {
            showJob?.cancel()
            showJob = job
        }
        job.start()
        return job
    }

    /** Ends the directory left, starts one for [serverId]. */
    private fun switchDirectory(serverId: String?) {
        directoryFlow.value?.close()
        directoryFlow.value = null
        val entry = serverId?.let(::entry) ?: return
        val modelScope = CoroutineScope(scope.coroutineContext + SupervisorJob(scope.coroutineContext[Job]))
        val model = DirectoryModel(modelScope, searchPauseMs, { q -> entry.account.directory(q) }, log)
        directoryFlow.value = model
        modelScope.launch { entry.timedFlow.map { it.snapshot.abilities }.distinctUntilChanged().collect(model::abilities) }
    }

    // Starting a conversation

    /** Opens the "new direct message" screen or the form of a new channel or private group of [serverId]. */
    fun openNew(serverId: String, kind: NewKind) {
        entry(serverId) ?: return
        dropRoomRequest()
        updateNav { ScreenRules.fromList(it).copy(selected = serverId, create = OpenNew(serverId, kind), accountScreen = null, directory = null) }
    }

    /** Ends the screen left, starts the one of [open]. */
    private fun switchNew(open: OpenNew?) {
        val old = newFlow.value
        if (old?.key == open) return
        newFlow.value = null
        old?.close()
        val entry = open?.let { entry(it.serverId) } ?: return
        val start = formStart?.takeIf { it.first == open }?.second ?: FormFields()
        formStart = null
        val modelScope = CoroutineScope(scope.coroutineContext + SupervisorJob(scope.coroutineContext[Job]))
        val picker = PeoplePicker(
            modelScope,
            searchPauseMs,
            { text -> entry.account.find(text) },
            log,
            NewRules.limit(open.kind),
            start.members,
            me = { me(entry) },
        )
        if (open.kind == NewKind.DIRECT) {
            newFlow.value = NewScreen.Direct(open, picker, modelScope)
            return
        }
        val form = NewRoomForm(
            modelScope,
            searchPauseMs,
            isPrivate = open.kind == NewKind.PRIVATE,
            check = { name ->
                // A form restored before its account signed in again waits for it: the check
                // would otherwise only say "not signed in".
                entry.timedFlow.first { it.snapshot.phase == AccountPhase.SignedIn }
                startCalls.checkRoomName(entry.account, name)
            },
            makeRoom = { room -> startCalls.createRoom(entry.account, room) },
            log = log,
            fields = start,
            members = picker,
            abilities = entry.timedFlow.map { it.snapshot.abilities }.distinctUntilChanged(),
        )
        newFlow.value = NewScreen.Room(open, form)
        modelScope.launch {
            // Created: the form gives way to the new room, opened by its id as any target (its
            // screen does not wait for the list's row); a failure to open it says why there.
            val rid = form.state.mapNotNull { it.created }.first()
            val opening = OpenTarget(open.serverId, AppTarget.Room(rid), form.state.value.name.trim(), ids.getAndIncrement())
            updateNav { ScreenRules.start(it, open, opening) }
        }
    }

    /** Start on the "new direct message" screen: the chosen people's direct room opens in its place. */
    fun startDirect() {
        val screen = newFlow.value as? NewScreen.Direct ?: return
        val chosen = screen.picker.chosen.value
        val target = NewRules.directTarget(chosen) ?: return
        entry(screen.key.serverId) ?: return
        dropRoomRequest()
        val opening = OpenTarget(screen.key.serverId, target, NewRules.directTitle(chosen), ids.getAndIncrement())
        // One change leaves the screen and starts the open: a second tap finds the screen gone.
        updateNav { ScreenRules.start(it, screen.key, opening) }
    }

    // The open room

    /**
     * Whether the closing of a room of [serverId] with [why] is to be said: a sign-out's once, and
     * not when the account's deletion signed it out, or may have: that is said itself.
     */
    private fun firstSaid(serverId: String, why: LocalizedText): Boolean = when {
        why != text("mobile.room.closed_signed_out") -> true
        entry(serverId)?.let { it.deletion.running.value || it.deleted.value || it.deletionUnsure.value } == true -> false
        else -> synchronized(signedOutSaid) { signedOutSaid.add(serverId) }
    }

    /**
     * Ends the session of the room left, or keeps it while its room stays on the stack ([stack]:
     * the room on screen and the ones under it); starts one for [room], or takes its kept one.
     * The kept sessions of rooms that left the stack end (a preview's handle is detached).
     */
    private fun switchRoom(room: OpenRoom?, stack: Set<OpenRoom>) {
        val gone = synchronized(keptSessions) {
            keptSessions.keys.filter { it !in stack }.mapNotNull { keptSessions.remove(it) }
        }
        gone.forEach { sayFilesLeft(it); it.close() }
        val old = sessionFlow.value
        if (old?.key == room) return
        sessionFlow.value = null
        if (old != null) {
            val keep = old.key in stack && old.phase.value !is RoomPhase.Closed
            if (keep) {
                // Under another room: what it started stops (Back shows it as it was left).
                old.hidden()
                synchronized(keptSessions) { keptSessions[old.key] = old }
            } else {
                sayFilesLeft(old)
                old.close()
            }
        }
        if (room == null) return
        // Back in front: the room's latest row of the list, if it has one.
        entry(room.serverId)?.let { e -> e.viewFlow.value.row(room.rid)?.let { e.openRowFlow.value = it } }
        synchronized(keptSessions) { keptSessions.remove(room) }?.let {
            sessionFlow.value = it
            return
        }
        // A room opened from a target: its handle is already open.
        val opened = targetSessionFlow.value?.takeIf { it.opening.serverId == room.serverId }?.take(room.rid)
        // The session's own work ends with it; an error in it is reported as the app's are.
        val sessionScope = CoroutineScope(scope.coroutineContext + SupervisorJob(scope.coroutineContext[Job]))
        val session = RoomSession(
            opened = opened,
            key = room,
            scope = sessionScope,
            appScope = scope,
            open = { observer -> FfiRoomHandle(roomAccount(room).openRoom(room.rid, observer)) },
            zone = ZoneId::systemDefault,
            post = ::post,
            postAction = { t, action, label -> post(t, action, label) },
            log = log,
            composer = composer(room),
            me = { entry(room.serverId)?.let { it.timedFlow.value.snapshot.me?.username ?: it.info.username } },
            onOpenThread = { id, tmid, focus -> openThread(room, id, focus, tmid) },
            clock = clock,
            staged = staged(room.serverId),
            stage = ::stage,
            deleteCopy = ::deleteCopy,
            suggestCalls = suggestCalls,
            commandMark = commandMark(room),
            uploadCancels = uploads::cancels,
            cancelUploads = { uploads.cancelAgain(room.serverId) },
            appClosed = uploads::closed,
            suspension = suspension(room.serverId),
            onMarkedUnread = { updateNav { ScreenRules.markedUnread(it, room) } },
            postLeft = { postFor(room, it) },
        )
        // A room opened anew: its account's "signed out" may be said again.
        synchronized(signedOutSaid) { signedOutSaid.remove(room.serverId) }
        val entry = entry(room.serverId)
        val mark = entry?.lost?.mark() ?: 0
        sessionFlow.value = session
        session.start { opened != null || roomReady(room) }
        sessionScope.launch {
            val closed = session.phase.first { it is RoomPhase.Closed } as RoomPhase.Closed
            // The facade ended it (deleted, left, signed out) or it could not be opened: on
            // screen it says why and the room under it comes back; under it, it leaves the stack.
            // A sign-out closes every room of the stack: it is said once.
            if (endSaid(room) && firstSaid(room.serverId, closed.why)) {
                if (entry == null || closed.why != text("mobile.room.closed_gone")) {
                    post(closed.why)
                } else {
                    // One sentence: that a message went with the room says its end too. Asked in
                    // the app's scope: this one ends with the room's screen. Nothing once the
                    // account was signed out or removed meanwhile.
                    scope.launch(start = CoroutineStart.UNDISPATCHED) {
                        val said = entry.lost.saidSince(room.rid, mark)
                        if (!said && entry(room.serverId) === entry && entry.timedFlow.value.snapshot.phase !is AccountPhase.SignedOut) post(closed.why)
                    }
                }
            }
            if (ScreenRules.stacked(navFlow.value, room)) updateNav { ScreenRules.dropRoom(it, room) }
        }
    }

    /** Ends the session of the thread left, starts one for [thread]. */
    private fun switchThread(thread: OpenThread?) {
        val old = threadSessionFlow.value
        if (old?.thread == thread) return
        threadSessionFlow.value = null
        old?.let { sayFilesLeft(it); it.close() }
        if (thread == null) return
        goneThreads -= composerKey(thread)
        val room = thread.room
        val focus = threadFocus?.takeIf { it.first == thread }?.second ?: ThreadFocus.None
        threadFocus = null
        val sessionScope = CoroutineScope(scope.coroutineContext + SupervisorJob(scope.coroutineContext[Job]))
        val session = RoomSession(
            key = room,
            thread = thread,
            scope = sessionScope,
            appScope = scope,
            open = { observer -> startCalls.openThread(roomAccount(room), room.rid, thread.id, observer) },
            zone = ZoneId::systemDefault,
            post = ::post,
            postAction = { t, action, label -> post(t, action, label) },
            log = log,
            composer = threadComposer(thread),
            me = { entry(room.serverId)?.let { it.timedFlow.value.snapshot.me?.username ?: it.info.username } },
            focus = focus,
            clock = clock,
            staged = staged(room.serverId),
            stage = ::stage,
            deleteCopy = ::deleteCopy,
            suggestCalls = suggestCalls,
            commandMark = commandMark(room),
            uploadCancels = uploads::cancels,
            cancelUploads = { uploads.cancelAgain(room.serverId) },
            appClosed = uploads::closed,
            suspension = suspension(room.serverId),
        )
        threadSessionFlow.value = session
        // A thread of a room opened from a target (a preview is in no list) opens over its room at once.
        session.start { fromTarget(room) || roomReady(room) }
        sessionScope.launch {
            val closed = session.phase.first { it is RoomPhase.Closed } as RoomPhase.Closed
            if (ThreadRules.threadGone(thread, closed.why)) scope.launch { threadGone(thread, session.draftRead.value) }
            // The facade ended it (the thread or its room gone, signed out) or it could not be
            // opened. A room that ends ends its thread too: the room's watcher says that, once.
            if (ScreenRules.thread(navFlow.value) == thread) {
                if (!ThreadRules.roomEnds(closed.why)) post(closed.why)
                updateNav { it.copy(thread = it.thread?.takeIf { t -> t != thread }) }
            }
        }
    }

    /**
     * [thread] is gone: what was typed there, and its replies that failed, come in front of the room's field. Its own
     * field empties only then. [read]: the field was compared with the core's draft ([Composer.kept]).
     */
    private suspend fun threadGone(thread: OpenThread, read: Boolean) {
        val key = composerKey(thread)
        val composer = threadComposer(thread)
        // A send still under way gives its text back when it is refused.
        composer.state.first { !it.sending }
        recovering.withLock {
            goneThreads += key
            val typed = composer.state.value.draftText
            val restored = !read && composer.isRestored(typed)
            if (!recoverThread(key, typed.ifEmpty { null }, restored) { composer.moved(typed) }) goneThreads -= key
        }
    }

    /** The replies in [kept] that failed in a thread gone before go the way of [threadGone], while their room is open. */
    private fun repliesFailed(serverId: String, kept: List<KeptMessage>) {
        val threads = kept.filter { it.failed }.mapNotNull { m -> m.tmid?.let { OpenThread(serverId, m.rid, it, it) } }.toSet()
        for (t in threads) if (t in goneThreads) scope.launch { recovering.withLock { recoverThread(t, null, restored = false) { "" } } }
    }

    /** False when nothing was moved: the room is not open, or the facade refused. */
    private suspend fun recoverThread(thread: OpenThread, draft: String?, restored: Boolean, more: () -> String): Boolean {
        val room = thread.room
        val session = sessionFlow.value?.takeIf { it.key == room } ?: synchronized(keptSessions) { keptSessions[room] } ?: return false
        return try {
            session.recoverThread(thread.tmid, draft, restored, more)
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            log("thread not recovered: ${e.javaClass.simpleName}")
            false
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
        sessionScope.launch { searchBlocks(room).collect(session::block) }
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
        synchronized(composers) { threadComposers.getOrPut(composerKey(thread)) { Composer(clock) } }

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
    fun restoreThread(thread: OpenThread, draft: String?, quotes: List<QuoteDraft>, edit: SavedEdit?, told: Boolean = false) {
        val c = threadComposer(thread)
        draft?.let { c.restore(it, told) }
        c.restoreQuotes(quotes)
        edit?.let(c::restoreEdit)
    }

    /** The suspension of account [serverId]: the state shown may be behind the core's. */
    private fun suspension(serverId: String) = object : Suspension {
        override fun lasts(): Boolean = try {
            entry(serverId)?.account?.state()?.phase == AccountPhase.Suspended
        } catch (e: IllegalStateException) {
            // The account was removed meanwhile.
            false
        }

        override suspend fun ended() {
            entry(serverId)?.timed?.first { it.snapshot.phase != AccountPhase.Suspended && !lasts() }
        }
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
    fun composer(room: OpenRoom): Composer = synchronized(composers) { composers.getOrPut(room) { Composer(clock) } }

    /** The unsent text of [room], for the activity's saved state; null when there is none (never a text being edited). */
    fun draft(room: OpenRoom): String? =
        synchronized(composers) { composers[room] }?.state?.value?.draftText?.takeIf { it.isNotEmpty() }

    /** Whether the core has the draft of [room] as it is here ([Composer.isTold]). */
    fun draftTold(room: OpenRoom): Boolean = synchronized(composers) { composers[room] }?.isTold == true

    /** The same of a thread's. */
    fun threadDraftTold(thread: OpenThread): Boolean = threadComposerOrNull(thread)?.isTold == true

    /** Puts a saved draft back after the process was killed ([Composer.restore]). */
    fun restoreDraft(room: OpenRoom, text: String, told: Boolean = false) = composer(room).restore(text, told)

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
        if (holdsLeave(screen)) return
        back(screen)
    }

    /**
     * Whether leaving [screen] waits ([LeaveRules]): a changed message edit of the room or thread
     * asks first ([MessageActions.leaving]), a form over a room asks with unsaved words and that of
     * the settings holds while it saves, the profile asks with unsaved edits. The question shows on [screen]. Back
     * asks it, and so does the room list beside [screen] (two panes) before it opens anything.
     */
    fun holdsLeave(screen: Screen): Boolean = LeaveRules.holds(
        screen,
        room = { key -> sessionFlow.value?.takeIf { it.key == key }?.actions?.holdLeave() == true },
        thread = { key -> threadSessionFlow.value?.takeIf { it.thread == key }?.actions?.holdLeave() == true },
        form = { panel -> (panelFlow.value[panel.key] as? FormModel)?.holdLeave() == true },
        profile = { id -> entry(id)?.profile?.holdLeave() == true },
    )

    /** Whose drafts [serverId] keeps, for the activity's saved state beside them. */
    fun draftsOwner(serverId: String): String? = synchronized(composers) { draftOwners.of(serverId) }

    /** Whether the drafts of a saved state, [userId]'s at [serverId], may come back ([DraftOwners.restores]). */
    fun restoresDrafts(serverId: String, userId: String?): Boolean = synchronized(composers) { draftOwners.restores(serverId, userId) }

    /** How many rooms and threads of [serverId] have a draft here ([composer]). */
    fun draftsHeld(serverId: String): Int = synchronized(composers) {
        val all = composers.filterKeys { it.serverId == serverId }.values + threadComposers.filterKeys { it.serverId == serverId }.values
        all.count { it.state.value.draftText.isNotBlank() }
    }

    /** Whether a room or thread of [serverId] keeps a changed message edit ([EditRules.keptOnLeave]), on screen or left. */
    private fun editsHeld(serverId: String): Boolean = synchronized(composers) {
        val all = composers.filterKeys { it.serverId == serverId }.values + threadComposers.filterKeys { it.serverId == serverId }.values
        all.any { EditRules.keptOnLeave(it.state.value) }
    }

    /**
     * What a sign-out or the removal of [serverId] deletes of what was typed or picked. What is being
     * typed in the rooms and the thread still open reaches the facade first. The drafts kept here
     * count too: those of a session the server ended are only here, as every message edit is (a draft
     * to the person who wrote it).
     */
    private suspend fun unsentOf(serverId: String): UnsentKinds {
        val entry = entry(serverId) ?: return UnsentKinds.NONE
        val open = synchronized(keptSessions) { keptSessions.values.toList() } + listOfNotNull(sessionFlow.value, threadSessionFlow.value)
        open.filter { it.key.serverId == serverId }.forEach(RoomSession::tellDraft)
        val u = startCalls.unsent(entry.account)
        return UnsentKinds(
            drafts = u.drafts > 0u || draftsHeld(serverId) > 0 || editsHeld(serverId) || formsHeld(serverId),
            messages = u.messages > 0u,
            files = u.files > 0u,
        )
    }

    private fun dropDrafts(serverId: String) {
        dropForms(serverId)
        goneThreads.removeAll { it.serverId == serverId }
        synchronized(composers) {
            draftOwners.forget(serverId)
            composers.keys.removeAll { it.serverId == serverId }
            threadComposers.keys.removeAll { it.serverId == serverId }
        }
    }

    /** [userId] is signed in at [serverId]: another user's drafts there go, and the forms with their words. */
    private fun draftsOf(serverId: String, userId: String) {
        synchronized(composers) {
            if (!draftOwners.signedIn(serverId, userId)) return
            // Emptied, not dropped: a screen restored after a process death holds its composer already.
            composers.filterKeys { it.serverId == serverId }.values.forEach(Composer::clear)
            threadComposers.filterKeys { it.serverId == serverId }.values.forEach(Composer::clear)
        }
        formStart = formStart?.takeIf { it.first.serverId != serverId }
        // Off the screen first: a form that is still being made does not come after the words went.
        updateNav { ScreenRules.withoutForms(it, serverId) }
        dropForms(serverId)
    }

    /** The messages waiting in the composers of [serverId] to be forwarded go ([Composer.dropForwarded]). */
    private fun dropForwarded(serverId: String) = synchronized(composers) {
        composers.filterKeys { it.serverId == serverId }.values.forEach(Composer::dropForwarded)
        threadComposers.filterKeys { it.serverId == serverId }.values.forEach(Composer::dropForwarded)
    }

    /** The status sheet of [serverId], over its account screen (closed with it). */
    fun openStatusSheet(serverId: String) {
        val entry = entry(serverId) ?: return
        if (StatusSheetRules.onScreen(navFlow.value, serverId)) entry.status.open()
    }

    fun closeStatusSheet(serverId: String) {
        entry(serverId)?.status?.close()
    }

    fun openAccountScreen(serverId: String) {
        dropRoomRequest()
        updateNav { it.copy(selected = serverId, accountScreen = serverId, notices = null, appSettings = null, profile = null) }
    }

    /** The own profile's screen, over the account screen of [serverId] (open: [openAccountScreen]). */
    fun openProfile(serverId: String) = updateNav { it.copy(profile = serverId, appSettings = null, notices = null) }

    /**
     * The navigation's collector, for [nav]: the status sheets, profile models and credential
     * sheets whose screens are gone are closed, each decided against the navigation as it is then.
     */
    private fun closeModels(nav: NavState) {
        // The encryption sheet and screen, and the ask before leaving, belong to the account on screen.
        for (e in accountsFlow.value) {
            if (nav.selected != e.serverId) e.encryption.closeScreensUnless { navFlow.value.selected == e.serverId }
            // The own keys' sheets belong to the account's screen.
            if (nav.accountScreen != e.serverId) e.keys.closeUnless { navFlow.value.accountScreen == e.serverId }
            // The reset's warning belongs to the profile screen, where its second factor is asked.
            if (!ProfileRules.onScreen(nav, e.serverId)) e.keys.cancelResetUnless { ProfileRules.onScreen(navFlow.value, e.serverId) }
        }
        if (leaveGuard.state.value.let { it != null && it.serverId != nav.selected }) leaveGuard.cancelUnless { id -> navFlow.value.selected == id }
        // The status sheet belongs to its account screen.
        for (e in accountsFlow.value) {
            if (!StatusSheetRules.onScreen(nav, e.serverId)) e.status.closeUnless { StatusSheetRules.onScreen(navFlow.value, e.serverId) }
        }
        // The profile's model lives while its screen is open (the screen opens it when drawn).
        for (e in accountsFlow.value) {
            if (!ProfileRules.onScreen(nav, e.serverId)) {
                // Its sheet goes with it (what was typed there too); a change under way goes on.
                e.credentials.closeUnless { ProfileRules.onScreen(navFlow.value, e.serverId) }
                e.deletion.closeUnless { ProfileRules.onScreen(navFlow.value, e.serverId) }
                e.profile.closeUnless { ProfileRules.onScreen(navFlow.value, e.serverId) }
            }
        }
    }

    /** The profile screen of [serverId] is drawn: its model reads the profile (a no-op while it is open). */
    fun showProfile(serverId: String) {
        val entry = entry(serverId) ?: return
        if (ProfileRules.onScreen(navFlow.value, serverId)) entry.profile.open()
    }

    /** The answer to the profile's "Discard them?": the screen closes on yes. */
    fun answerProfileDiscard(serverId: String, discard: Boolean) {
        val entry = entry(serverId) ?: return
        if (entry.profile.answerDiscard(discard)) back(Screen.Profile(serverId))
    }

    /** The sheet that changes the own password or e-mail of [serverId], over its profile screen. */
    fun openCredentials(serverId: String, kind: CredentialKind) {
        // The reset's turn opens only through its confirmed warning (`confirmKeyReset`).
        if (kind == CredentialKind.ENCRYPTION_RESET) return
        val entry = entry(serverId) ?: return
        if (ProfileRules.onScreen(navFlow.value, serverId)) entry.credentials.open(kind)
    }

    fun closeCredentials(serverId: String) {
        entry(serverId)?.credentials?.close()
    }

    /** "Delete my account…" of [serverId]: the sheet over its profile screen, where the server allows it. */
    fun openDeletion(serverId: String) {
        val entry = entry(serverId) ?: return
        val profile = entry.profile.state.value.profile ?: return
        val deletion = profile.deletion
        if (profile.canSend && deletion.allowed && ProfileRules.onScreen(navFlow.value, serverId)) entry.deletion.open(deletion.confirm)
    }

    fun closeDeletion(serverId: String) {
        entry(serverId)?.deletion?.close()
    }

    /**
     * The own account of [entry] was deleted. Said once: by the login screen, in place of any
     * sign-out reason, until somebody signs in; by a notice where that screen is not in front (or
     * the workspace is gone, or in use again). The drafts go as with a sign-out of the user's own.
     */
    private fun accountDeleted(entry: AccountEntry) {
        val signedOut = phaseNow(entry) is AccountPhase.SignedOut
        entry.deletionUnsureFlow.value = false
        if (signedOut) {
            dropDrafts(entry.serverId)
            entry.deletedFlow.value = true
        }
        if (!signedOut || !showsLogin(entry)) postOf(entry, text("legal.delete_done"))
    }

    /**
     * The deletion of [entry] ended with [end], not deleted or not known; true when it is said
     * already: the outcome is not known and the account is signed out by now. The login screen says
     * it where the server ended the session and that screen is in front; else a notice, which does
     * not promise a sign-out that has happened.
     */
    private fun deletionEnded(entry: AccountEntry, end: DeleteEnd): Boolean {
        // Signed in again since the call began: that clears the doubt, as any sign-in does, and the
        // session may be another person's.
        if (entry.signIns != entry.signInsAtDeletion) return false
        entry.deletionUnsureFlow.update { DeleteRules.unsure(it, end) }
        if ((end as? DeleteEnd.Failed)?.unsure != true) return false
        val signedOut = phaseNow(entry) as? AccountPhase.SignedOut ?: return false
        if (signedOut.reason == null || !showsLogin(entry)) postOf(entry, text("mobile.delete.unknown_signed_out"))
        return true
    }

    /** The facade's phase of [entry] as an answer left it (the flow's may lag); null for a removed account. */
    private fun phaseNow(entry: AccountEntry): AccountPhase? = if (entry(entry.serverId) !== entry) {
        null
    } else {
        try {
            accountPhase(entry.account)
        } catch (_: IllegalStateException) {
            null
        }
    }

    private fun showsLogin(entry: AccountEntry): Boolean =
        DeleteRules.showsLogin(navFlow.value, accountsFlow.value.map { it.serverId }, entry.serverId)

    /** Posts [text] about the account of [entry], named: another workspace may be on screen. */
    private fun postOf(entry: AccountEntry, text: LocalizedText) = post(text("mobile.delete.notice", "server" to label(entry), "text" to text))

    /** "Choose a picture" answered with [item]: copied and sent as the avatar of [serverId]. */
    fun pickAvatar(serverId: String, item: PickedItem) {
        entry(serverId)?.profile?.pickAvatar(item)
    }

    /** The third-party notices, over the account screen of [serverId] (open: [openAccountScreen]) or the settings over it. */
    fun openNotices(serverId: String) = updateNav { it.copy(notices = serverId) }

    /** The app's settings, over the account screen of [serverId] (open: [openAccountScreen]). */
    fun openAppSettings(serverId: String) = updateNav { it.copy(appSettings = serverId, notices = null, profile = null) }

    /** Shows the app's theme mode at once and saves it (`set_app_settings`). */
    fun setThemeMode(mode: ThemeMode) = appSettingsModel.setTheme(mode)

    /** Shows the app's language and saves it; the activity is made again in it. */
    fun setLanguage(language: AppLanguage) = appSettingsModel.setLanguage(language)

    /** Shows the app's clock at once and saves it. */
    fun setClock(mode: ClockMode) = appSettingsModel.setClock(mode)

    /** Shows and saves the app's settings as a whole ([appSettings]). */
    fun setAppSettings(settings: AppSettings) = appSettingsModel.update { settings }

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
        entry.find.typed(query)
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
        entry.find.close()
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

    /** The staged copies of account [serverId] (a removed account's: kept by nobody). */
    private fun staged(serverId: String): StagedFiles = entry(serverId)?.staged ?: StagedFiles(::deleteCopy)

    /** Copies a picked item into the outgoing directory, within [maxBytes] ([Staging.stage]); called on an I/O thread. */
    private suspend fun stage(item: PickedItem, maxBytes: Long?, active: () -> Boolean): StagedCopy {
        // Copied already, while the other app's permission held.
        if (item is SharedFile) return item.take(maxBytes)
        val root = outgoingDir ?: throw java.io.IOException("no outgoing directory")
        // On the sheet's I/O thread already, without a switch back: a copy that finished is
        // never discarded by a cancellation on the way back (the sheet deletes it then).
        return Staging.stage(root, item, maxBytes, extensionOf, active)
    }

    /**
     * Copies a picked picture for `set_avatar` into a directory of its own under the outgoing
     * directory ([Staging.AVATAR_PREFIX]), never past [maxBytes]; on an I/O thread.
     */
    private suspend fun stageAvatar(item: PickedItem, maxBytes: Long): StagedCopy = withContext(Dispatchers.IO) {
        val root = outgoingDir ?: throw java.io.IOException("no outgoing directory")
        Staging.stage(root, item, maxBytes, extensionOf, { true }, prefix = Staging.AVATAR_PREFIX)
    }

    /** A new file for the camera's picture, in a staging directory of its own; null without one. */
    fun cameraFile(): StagedCopy? {
        val root = outgoingDir ?: return null
        return try {
            val dir = Staging.newDir(root)
            val name = "IMG_" + java.text.SimpleDateFormat("yyyyMMdd_HHmmss", java.util.Locale.ROOT).format(java.util.Date()) + ".jpg"
            StagedCopy(Staging.fileIn(dir, name), name, "image/jpeg", 0)
        } catch (e: java.io.IOException) {
            log("camera file: ${e.javaClass.simpleName}")
            null
        }
    }

    /** Deletes a staged copy's directory off the main thread; only a directory right under the outgoing directory. */
    fun deleteCopy(dir: java.io.File) {
        val root = outgoingDir ?: return
        if (dir.absoluteFile.parentFile != root.absoluteFile) return
        scope.launch(Dispatchers.IO) { dir.deleteRecursively() }
    }

    /** At start: the copies an earlier process left (no upload lists them, older than a day) go. */
    private fun sweepOutgoing() {
        val root = outgoingDir ?: return
        val keep = accountsFlow.value.flatMapTo(HashSet()) { it.staged.dirs() }
        scope.launch(Dispatchers.IO) {
            // An avatar's copy of an earlier process goes whatever its age: its call has answered or never will.
            val removed = Staging.sweep(root, keep, System.currentTimeMillis(), avatarsBefore = bornAtMs)
            if (removed > 0) log("outgoing: $removed old copies removed")
        }
    }

    /**
     * An account signed out or was removed: every copy an earlier process left goes, whatever its
     * age, but those an upload lists. One of this process stays: the camera or another account's
     * sheet may hold it.
     */
    private fun sweepEarlier() {
        val root = outgoingDir ?: return
        val keep = accountsFlow.value.flatMapTo(HashSet()) { it.staged.dirs() }
        scope.launch(Dispatchers.IO) {
            val removed = Staging.sweepNamed(root, leftBefore, keep)
            if (removed > 0) log("outgoing: $removed copies of an earlier process removed")
        }
    }

    /** The downloads of account [serverId]; null when it is not configured. */
    fun downloads(serverId: String): Downloads? = entry(serverId)?.downloads

    /** `Account.download` with its progress handed on (the facade calls it on its callback thread). */
    private fun fetcher(account: Account) = Fetcher { url, name, maxBytes, progress ->
        val listener = object : TransferListener {
            override fun onProgress(done: ULong, total: ULong?) = progress(done.toSafeLong(), total?.toSafeLong())
        }
        val file = account.download(url, name, maxBytes?.toULong(), listener)
        LocalFile(file.path, file.contentType, file.size.toSafeLong())
    }

    /**
     * Runs [block] on the app's scope (I/O work of the screens that must outlive a rotation: a
     * copy to a file the user picked). [block]'s errors are its own to say.
     */
    fun background(block: suspend () -> Unit) {
        scope.launch(Dispatchers.IO) { block() }
    }

    /**
     * The file a "Save to phone" waits to copy while the system's picker is open; kept here so
     * that a rotation meanwhile does not lose it (a process death does).
     */
    val pendingSave = java.util.concurrent.atomic.AtomicReference<FileRef?>(null)

    /** The viewer's file action that waits for a download; a step to an older page's picture is not made under it. */
    val viewerFile = WaitingFile { turnerFlow.value?.stay() }

    /** Opens [media] over its room or thread, while that is on screen. */
    fun openMedia(media: OpenMedia) = updateNav { ScreenRules.openMedia(it, media) }

    /** Ends the way of the viewer left, starts the one from [media] unless the viewer went there itself. */
    private fun switchPictures(media: OpenMedia?) {
        if (media != null && turnerFlow.value?.knows(media) == true) return
        turnerJob?.cancel()
        viewerFile.clear()
        val turner = media?.let { m ->
            PictureTurner(m, loadOlder = { olderPictures(m) }) { from, to -> updateNav { ScreenRules.turnPicture(it, from, to) } }
        }
        turnerFlow.value = turner
        turnerJob = turner?.takeIf { media.from != PictureFrom.QUOTE }?.start(scope, pictureRows(media))
    }

    private fun sessionsOf(thread: OpenThread?) = if (thread != null) threadSessionFlow else sessionFlow

    /** The timeline [thread] of [room], or the room's own, while its session is there. */
    private fun sessionOf(room: OpenRoom, thread: OpenThread?): Flow<RoomSession?> =
        sessionsOf(thread).map { s -> s?.takeIf { it.key == room && it.thread == thread } }

    @Suppress("UNCHECKED_CAST")
    private fun filesOf(room: OpenRoom): RoomFilesModel? = panelFlow.value[PanelKey(room, PanelKind.FILES)] as? RoomFilesModel

    /** The pictures [media] can go on to, as they are now ([PictureRows]). */
    @OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
    private fun pictureRows(media: OpenMedia): Flow<PictureRow?> =
        if (media.from == PictureFrom.FILES) {
            panelFlow.map { filesOf(media.room) }.distinctUntilChanged()
                .flatMapLatest { it?.state ?: flowOf(null) }
                .map { it?.let { files -> PictureRows.of(files, media.room) } }
        } else {
            sessionOf(media.room, media.thread).distinctUntilChanged().flatMapLatest { s ->
                s?.view?.map { PictureRows.of(it, media.room, media.thread, s.shownRows(it.epoch)) } ?: flowOf(null)
            }
        }

    private fun olderPictures(media: OpenMedia) {
        if (media.from == PictureFrom.FILES) {
            val files = filesOf(media.room) ?: return
            if (files.state.value.error != null) files.retry() else files.reachedEnd()
        } else {
            sessionsOf(media.thread).value?.takeIf { it.key == media.room && it.thread == media.thread }?.loadOlder()
        }
    }

    /** The place of the viewer's picture for the saved state; null when its message is not loaded. */
    private fun savedPicture(media: OpenMedia): SavedPicture? {
        val id = media.card ?: return null
        if (media.from == PictureFrom.FILES) return SavedPicture(id, 0, media.from, null)
        val view = sessionsOf(media.thread).value?.takeIf { it.key == media.room && it.thread == media.thread }?.view?.value ?: return null
        return PictureRows.saved(view, media)
    }

    /**
     * After a process death: the viewer opens on [saved] over [nav]'s room or thread again. A message
     * that is not on the first page is shown there as a search hit is; a file only from the list's
     * first page. Another screen meanwhile ends it, and so does [REOPEN_MS]: a picture that comes up
     * later would come unasked.
     */
    private suspend fun reopen(saved: SavedPicture, nav: NavState) {
        coroutineScope {
            val work = launch {
                val media = if (saved.from == PictureFrom.FILES) savedFile(saved, nav) else savedPicture(saved, nav)
                media?.let(::openMedia)
            }
            val watch = launch {
                navFlow.first { !ScreenRules.sameScreen(it, nav) }
                work.cancel()
            }
            work.invokeOnCompletion { watch.cancel() }
        }
        reopening = null
    }

    private suspend fun savedFile(saved: SavedPicture, nav: NavState): OpenMedia? {
        val room = nav.room ?: return null
        val files = panelFlow.map { filesOf(room) }.filterNotNull().first()
        val row = files.state.first { it.loaded || it.error != null }.hits.firstOrNull { it.fileId == saved.id } ?: return null
        return row.takeIf { FilesRules.tap(it) == FileTap.VIEW }?.let { PictureRows.media(it, room) }
    }

    private suspend fun savedPicture(saved: SavedPicture, nav: NavState): OpenMedia? {
        val room = nav.room ?: return null
        val session = sessionOf(room, nav.thread).filterNotNull().first()
        return withTimeoutOrNull(REOPEN_MS) { PictureRows.find(saved, session.view, room, nav.thread, session::show) }
    }

    /** Opens [text]'s page over its room or thread, while that is on screen; it closes once the message is gone ([closeWhenGone]). */
    fun openText(text: OpenText) = updateNav { ScreenRules.openText(it, text) }

    /** Closes [text]'s page when its message is no longer in the timeline it was opened from. */
    private suspend fun closeWhenGone(text: OpenText) {
        val watch = TextWatch(text.id, text.tsMs)
        (if (text.thread != null) threadSessionFlow else sessionFlow)
            .flatMapLatest { s -> s?.takeIf { it.key == text.room && it.thread == text.thread }?.timeline ?: flowOf(null) }
            .first { it != null && watch.gone(it) }
        updateNav { if (it.text === text) it.copy(text = null) else it }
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
        var decision = RoomRequestResolver.await(request, entry.viewFlow, signedIn)
        // A notification's room can be newer than the list: the list is the one of before the
        // app went away (the account may still be suspended), and the first message of a new
        // conversation names a room that only the resume's sync brings. "Not in your list" is
        // said only when the room has not arrived in time; a newer request ends the wait.
        val tapped = request.rid
        if (request.listOnly && tapped != null && decision.first == RoomRequestDecision.NotFound) {
            withTimeoutOrNull(pushRoomWaitMs) { entry.viewFlow.first { it.row(tapped) != null } }
                ?.let { decision = RoomRequestDecision.Open(tapped) to it }
        }
        // The request may have been replaced while this waited.
        if (!roomRequestFlow.compareAndSet(request, null)) return
        when (val d = decision.first) {
            is RoomRequestDecision.Open -> {
                entry.openRowFlow.value = decision.second.row(d.rid)
                val room = OpenRoom(request.serverId, d.rid)
                updateNav { ScreenRules.requested(it, room, request.tmid, ::written) }
                // A link to a message: shown in the room once it is on screen.
                request.messageId?.let { showMessage(ShowRoom.Id(room), it) }
            }
            // Not in the list: the facade asks the server (a room not joined opens as a preview).
            // The link's values are never shown: "Opening…" has no title.
            RoomRequestDecision.NotFound -> {
                if (request.listOnly) {
                    updateNav { ScreenRules.accountList(it, request.serverId) }
                    post(text("mobile.link.room_not_found"))
                    return
                }
                val target = RoomRequestRules.target(request)
                if (target == null) post(text("mobile.link.room_not_found")) else openLinkTarget(request.serverId, target, request.messageId)
            }
            RoomRequestDecision.Wait -> Unit
        }
    }

    /**
     * Opens [target] of a `rocketchat://room` link whose room the list lacks (what was over the
     * list is replaced) and, when the link names a message ([messageId]), shows it there once the
     * room is on screen ([showMessage]: `locate`, then the thread or the reveal).
     */
    internal fun openLinkTarget(serverId: String, target: AppTarget, messageId: String?) {
        // The link's values are never shown: "Opening…" has no title.
        val opening = startOpen(serverId, target, "", over = false) ?: return
        if (messageId == null) return
        scope.launch {
            val nav = navFlow.first { it.opening != opening }
            val rid = lastOpened?.takeIf { (o, _) -> o == opening }?.second ?: return@launch
            val room = OpenRoom(serverId, rid)
            if (nav.room == room) showMessage(ShowRoom.Id(room), messageId)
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
    fun back(screen: Screen) {
        val share = (screen as? Screen.Pick)?.pick?.takeIf { it.shared != null }
        // A second tap finds the page gone.
        if (share != null && navFlow.value.pick !== share) return
        updateNav { ScreenRules.back(it, screen) ?: it }
        if (share?.shared?.within == false) leaveChannel.trySend(Unit)
    }

    fun showDiagnostics(show: Boolean) {
        if (show) dropRoomRequest()
        updateNav { it.copy(diagnostics = show && debug) }
    }

    fun post(text: LocalizedText, action: UserAction? = null, label: LocalizedText? = null) =
        messagesFlow.update { it + UserMessage(ids.getAndIncrement(), text, action, label) }

    /** The action button of a message was tapped. */
    fun act(action: UserAction) {
        when (action) {
            is UserAction.OpenRoom -> {
                val entry = entry(action.serverId) ?: return
                endReopen()
                closeSearch(entry)
                roomRequestFlow.value = RoomRequest(action.serverId, action.rid, null, action.tmid)
            }
            // The same reveal again, by the chain (the room, or its thread, opened again if left).
            is UserAction.Show -> showMessage(ShowRoom.Id(action.room), action.messageId, action.tsMs?.let { MessagePlace(action.threadId, it) })
        }
    }

    fun consumeMessage(id: Long) = messagesFlow.update { list -> list.filterNot { it.id == id } }

    fun dismissWarning() {
        warningFlow.value = null
    }

    // Links

    /** Hands a `rocketchat://` link to the core once it has started; the link is never logged. */
    fun handleLink(url: String) {
        if (!fromOutside("link")) return
        endReopen()
        linksTaken.incrementAndGet()
        scope.launch {
            lifecycle.state.first { it == StartState.Started }
            val before = browserLogins()
            val route = try {
                LinkRouter.route(rustket.handleUrl(url)) { id -> entry(id)?.info?.url ?: id }
            } catch (e: FfiException) {
                log("link failed: ${e.javaClass.simpleName}")
                // The error does not name the account: the browser logins of ours still
                // pending are the candidates.
                LinkRouter.failed(ErrorText.info(e), before, browserLogins())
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

    /** Sign out of [serverId], after the asks and their question ([LeaveGuard]). */
    fun askLogout(serverId: String) {
        val entry = entry(serverId) ?: return
        if (entry.signingOutFlow.value) return
        leaveGuard.ask(serverId, Leave.LOGOUT)
    }

    /** Remove [serverId], after the asks, the warning while a generated passphrase waits, then its confirmation. */
    fun askRemove(serverId: String) {
        if (entry(serverId) == null) return
        leaveGuard.ask(serverId, Leave.REMOVE)
    }

    /** "Sign out anyway" / "Remove anyway" of the question on screen. */
    fun leaveAnyway() = leaveGuard.goOn()

    fun cancelLeave() = leaveGuard.cancel()

    /** The warning's "Show password": the save screen of the account (in place of the warning). */
    fun leaveToSave() {
        val ask = leaveGuard.state.value ?: return
        leaveGuard.cancel()
        openEncryption(ask.serverId, EncryptionOpen.SAVE)
    }

    /** The removal's confirmation answered yes. */
    fun confirmRemove() {
        leaveGuard.confirmed()?.let(::removeServer)
    }

    /** Opens the passphrase sheet or the save screen of [serverId], when its state has it. */
    fun openEncryption(serverId: String, open: EncryptionOpen) {
        entry(serverId)?.encryption?.open(open)
        // A sign-in since may have found the secure storage usable: the password is in it then.
        if (open == EncryptionOpen.SAVE && secrets.value != SecretsBackend.PLATFORM) {
            scope.launch {
                try {
                    readSecrets()
                } catch (e: CancellationException) {
                    throw e
                } catch (e: Exception) {
                    log("secretsStatus failed: ${e.javaClass.simpleName}")
                }
            }
        }
    }

    /** "Change passphrase" on the account screen of [serverId]. */
    fun openPassphraseChange(serverId: String) {
        entry(serverId)?.keys?.openChange()
    }

    /**
     * "Reset E2E password" (the account screen) or "Forgot your E2E password?" (the passphrase
     * sheet, which closes): the profile screen of [serverId], where the second factor is asked,
     * with the reset's warning over it, where the reset is offered.
     */
    fun askKeyReset(serverId: String) {
        val entry = entry(serverId) ?: return
        if (!KeyRules.section(entry.timedFlow.value.snapshot.encryption, KeyRules.signedIn(entry.timedFlow.value.snapshot.phase)).reset) return
        entry.encryption.closeUnlock()
        dropRoomRequest()
        updateNav { it.copy(selected = serverId, accountScreen = serverId, profile = serverId, notices = null, appSettings = null) }
        entry.keys.askReset()
    }

    /** The warning confirmed: the second factor's turn of the credentials' sheet, for the reset (never without the warning). */
    fun confirmKeyReset(serverId: String) {
        val entry = entry(serverId) ?: return
        if (entry.keys.confirmReset() && ProfileRules.onScreen(navFlow.value, serverId)) entry.credentials.open(CredentialKind.ENCRYPTION_RESET)
    }

    fun cancelKeyReset(serverId: String) {
        entry(serverId)?.keys?.cancelReset()
    }

    /** The app's screens went to the background: the encryption screens drop their passphrases, the credentials and deletion sheets their secret fields. */
    fun appHidden() {
        accountsFlow.value.forEach {
            it.encryption.background()
            it.keys.background()
            it.credentials.background()
            it.deletion.background()
        }
    }

    /** The app's screens are in front again: an open save screen asks for its passphrase again. */
    fun appShown() {
        accountsFlow.value.forEach { it.encryption.foreground() }
    }

    fun removeServer(serverId: String) {
        val signedOut = entry(serverId)?.flows?.state?.value?.phase is AccountPhase.SignedOut
        val left = if (signedOut) null else pushTokens.leaving()
        scope.launch {
            try {
                rustket.removeServer(serverId)
            } catch (e: FfiException) {
                post(ErrorText.of(e))
            } finally {
                // It does not wait for the server's answer.
                left?.invoke(false)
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
        // Before the accounts show: the start's own, on the first call.
        if (current.isEmpty() && next.isNotEmpty() && navFlow.value.atStart == null) {
            val start = ScreenRules.startAccount(lastAccount.get(), next.map { it.serverId to it.timedFlow.value.snapshot.phase })
            navFlow.update { it.copy(atStart = start) }
        }
        accountsFlow.value = next
        // A removed server may have been the last one signed in.
        pushTokens.accountsChanged()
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
        uploads.accountOpened(entry.uploads)
        entry.filter = FilterSender(scope, searchPauseMs) { account.setRoomFilter(it) }
        entry.find = FindSearch(scope, searchPauseMs, { text -> account.find(text) }, log)
        entry.jobs += entry.filter.job
        entry.downloads = Downloads(scope, fetcher(account), fileExists)
        entry.staged = StagedFiles(::deleteCopy)
        entry.status = OwnStatusModel(
            statusCalls(account),
            scope,
            actionScope = scope,
            wallClock = wallClock,
            zone = zone,
            me = { entry.timedFlow.value.snapshot.me },
            post = ::post,
            log = log,
        )
        entry.report = ReportModel(
            reportCalls(entry),
            actionScope = scope,
            max = ::reportBound,
            post = ::post,
            log = log,
        )
        entry.calls = CallsModel(callCalls(account), scope, callChoice, taps = callTaps, open = ::holdCall, post = ::postFor, log = log, handedMs = callHandedMs)
        entry.profile = ProfileModel(
            profileCalls(account),
            scope,
            actionScope = scope,
            stage = ::stageAvatar,
            dropCopy = { deleteCopy(it.dir) },
            post = ::post,
            log = log,
        )
        entry.credentials = CredentialModel(
            credentialCalls(account),
            entry.profile,
            scope,
            actionScope = scope,
            post = ::post,
            log = log,
            // Only while it is signed out (the facade's state as the answer left it, not the
            // flow's, which may lag): a sign-in since the reset is a new session.
            keysReset = { if (account.state().phase is AccountPhase.SignedOut) entry.keysResetFlow.value = true },
        )
        val deletion = deleteCalls(account)
        entry.deletion = DeleteModel(
            { secret, relinquish ->
                entry.signInsAtDeletion = entry.signIns
                deletion.delete(secret, relinquish)
            },
            entry.profile,
            actionScope = scope,
            post = { postOf(entry, it) },
            log = log,
            deleted = { accountDeleted(entry) },
            ended = { deletionEnded(entry, it) },
        )
        entry.encryptionCalls = encryptionCalls(account)
        entry.encryption = EncryptionModel(entry.encryptionCalls, scope, actionScope = scope, log = log, post = ::post)
        entry.keys = KeysModel(keyCalls(account), actionScope = scope, post = ::post, log = log)
        entry.lost = LostMessages(
            keptCalls(account),
            leaving = { entry.signingOutFlow.value || entry.deletion.running.value },
            post = ::post,
            log = log,
            kept = { repliesFailed(entry.serverId, it) },
        )
        // The search starts closed: a filter the facade kept (a search open when the process
        // ended) is cleared.
        entry.filter.now("")
        entry.watcher = scope.launch { watchState(entry) }
        entry.jobs += entry.watcher
        entry.jobs += scope.launch { entry.flows.notices.collect { onNotice(entry, it) } }
        // Also once by itself: a notice from before the observer was set is not repeated.
        entry.jobs += scope.launch { tellCutUploads(entry) }
        entry.jobs += scope.launch {
            entry.timedFlow.map { it.snapshot.keptRevision }.distinctUntilChanged().collect { entry.lost.look() }
        }
        // The encryption screens follow the account's state, never ahead of it.
        entry.jobs += scope.launch {
            entry.timedFlow.map { it.snapshot.encryption }.distinctUntilChanged().collect { entry.encryption.stateChanged(it) }
        }
        entry.jobs += scope.launch {
            entry.timedFlow.map { it.snapshot.encryption to KeyRules.signedIn(it.snapshot.phase) }.distinctUntilChanged()
                .collect { (e, signedIn) -> entry.keys.stateChanged(e, signedIn) }
        }
        // The reset's and the deletion's words on the login screen last until the account is signed
        // in again. A resume is no sign-in: the session it starts may be the one the server ends.
        entry.jobs += scope.launch {
            entry.timedFlow.map { KeyRules.signedIn(it.snapshot.phase) }.distinctUntilChanged().collect {
                if (it) {
                    entry.keysResetFlow.value = false
                    entry.deletedFlow.value = false
                    entry.signIns++
                    entry.deletionUnsureFlow.value = false
                }
            }
        }
        entry.jobs += scope.launch { entry.deletion.followProfile() }
        // The own-account screens write only while the account is connected; they follow it.
        entry.jobs += scope.launch {
            entry.timedFlow.map { connected(it.snapshot) }.distinctUntilChanged().collect { c ->
                entry.status.connected(c)
                entry.profile.connected(c)
            }
        }
        // An open status sheet reads its options again when the account's state changes.
        entry.jobs += scope.launch {
            entry.timedFlow.map { it.snapshot.revision }.distinctUntilChanged().conflate().collect {
                entry.status.stateChanged()
                entry.profile.stateChanged()
            }
        }
        entry.jobs += scope.launch {
            // A room read elsewhere: its notification goes, once the account has caught up after a
            // return, and with each change of a row while the app is in the foreground. The
            // state comes before the list of the same change: the list says itself what it holds.
            val upToDate = entry.timedFlow.map { connected(it.snapshot) && it.snapshot.sync is SyncStatus.Idle }.distinctUntilChanged()
            combine(entry.flows.roomList, upToDate, foregroundFlow) { list, now, fg ->
                if (now && fg) ReadElsewhere.readUpTo(list) else emptyMap()
            }
                .distinctUntilChanged()
                .conflate()
                .collect { read -> if (read.isNotEmpty()) pushCancels.readElsewhere(entry.serverId, read) }
        }
        entry.jobs += scope.launch {
            // Off the main thread; a slow screen gets the newest list, not every one.
            var knows = false
            combine(entry.flows.roomList, entry.foldedFlow, entry.searchFoldedFlow) { list, folded, searchFolded ->
                Triple(list, folded, searchFolded)
            }
                .conflate()
                .collect { (list, folded, searchFolded) ->
                    knows = ListRules.knowsRooms(list, knows)
                    val view = RoomListView.of(list, folded, searchFolded, knows)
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
        entry.lost.close()
        uploads.accountGone(entry.uploads)
        pushCancels.account(entry.serverId)
        entry.status.close()
        entry.report.close()
        dropCalls(entry)
        entry.credentials.close()
        entry.deletion.close()
        entry.encryption.closeScreens()
        entry.keys.closeScreens()
        entry.profile.close()
        entry.downloads.drop()
        entry.staged.dropAll()
        sweepEarlier()
        audio?.stopWhere { it.serverId == entry.serverId }
        updateNav {
            it.copy(
                room = it.room?.takeIf { r -> r.serverId != entry.serverId },
                below = it.below.filter { l -> l.room.serverId != entry.serverId },
                notices = it.notices?.takeIf { id -> id != entry.serverId },
                appSettings = it.appSettings?.takeIf { id -> id != entry.serverId },
                profile = it.profile?.takeIf { id -> id != entry.serverId },
                opening = it.opening?.takeIf { o -> o.serverId != entry.serverId },
                directory = it.directory?.takeIf { id -> id != entry.serverId },
                searchAll = it.searchAll?.takeIf { id -> id != entry.serverId },
                create = it.create?.takeIf { c -> c.serverId != entry.serverId },
            )
        }
        dropDrafts(entry.serverId)
        avatarEvents.dropAccount(entry.serverId)
        roomRequestFlow.update { it?.takeIf { request -> request.serverId != entry.serverId } }
        // AccountFlows first: it removes the observer, which a closed account cannot.
        entry.flows.close()
        entry.account.close()
    }

    /**
     * Whether an account is signed in, for the device token ([PushAccounts.signedIn]); from the
     * states [watchState] took, so that each change of the answer is followed by its event.
     */
    private fun someoneSignedIn(): Boolean? = PushAccounts.signedIn(accountsFlow.value.map { it.timedFlow.value.snapshot.phase })

    private suspend fun watchState(entry: AccountEntry) {
        var lastPhase: String? = null
        var wasSignedIn = false
        var lastUser: String? = null
        var wasOnline = false
        var lastForPush: Boolean? = null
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
            uploads.accountActive(entry.uploads, snapshot.uploadsActive.toInt())
            // After the state it is read from ([someoneSignedIn]); not for each suspend and resume.
            val forPush = PushAccounts.signedIn(snapshot.phase)
            if (forPush != lastForPush) pushTokens.accountsChanged()
            lastForPush = forPush
            if (snapshot.phase is AccountPhase.SignedIn) entry.errorFlow.value = null
            if (snapshot.login?.twoFactor == null) entry.codeSpentFlow.value = false
            val signedIn = snapshot.phase == AccountPhase.SignedIn || snapshot.phase == AccountPhase.Suspended
            val user = snapshot.me?.userId
            // Signed out, or another user signed in between two states this saw.
            if (wasSignedIn && (!signedIn || user != null && lastUser != null && user != lastUser)) signedOut(entry)
            if (signedIn && user != null) draftsOf(entry.serverId, user)
            // Signed in (again), or back online: avatars that failed meanwhile are asked again.
            val online = signedIn && snapshot.connection is Connection.Online
            if (signedIn && !wasSignedIn || online && !wasOnline) avatarEvents.retry(entry.serverId)
            if (signedIn && !wasSignedIn) askAfterSignIn()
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
     * sign-in ([draftsOf]; a sign-out of the user's own drops them, [logout]), without the
     * messages they were to forward ([dropForwarded]).
     */
    private fun signedOut(entry: AccountEntry) {
        dropForms(entry.serverId)
        pushCancels.account(entry.serverId)
        closeSearch(entry)
        // A report being written is about this account's people: it goes with the sign-out (a
        // report already sent runs on and says how it ended by a notice).
        entry.report.close()
        dropCalls(entry)
        entry.openRowFlow.value = null
        updateNav {
            it.copy(
                room = it.room?.takeIf { room -> room.serverId != entry.serverId },
                below = it.below.filter { l -> l.room.serverId != entry.serverId },
                accountScreen = it.accountScreen?.takeIf { id -> id != entry.serverId },
                opening = it.opening?.takeIf { o -> o.serverId != entry.serverId },
                directory = it.directory?.takeIf { id -> id != entry.serverId },
                searchAll = it.searchAll?.takeIf { id -> id != entry.serverId },
                create = it.create?.takeIf { c -> c.serverId != entry.serverId },
            )
        }
        // After the room being opened left: it puts no picked message into its composer any more.
        dropForwarded(entry.serverId)
        avatarEvents.dropAccount(entry.serverId)
        // The facade removed the account's files: nothing downloaded stays, no sound plays on.
        entry.downloads.drop()
        audio?.stopWhere { it.serverId == entry.serverId }
        // The facade dropped the account's uploads: their copies go.
        entry.staged.dropAll()
        sweepEarlier()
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
            // Its row waits, failed, in the uploads of the room (or thread) opened next.
            is AccountNotice.UploadFailed -> post(
                text("mobile.notice.upload_failed"),
                UserAction.OpenRoom(entry.serverId, notice.rid, notice.tmid),
                text("mobile.notice.show"),
            )
            AccountNotice.UploadsCut -> scope.launch { tellCutUploads(entry) }
        }
    }

    /**
     * Says once which files the end of an earlier process cut off ([UploadTexts.cut]). The answer
     * takes them off the disk, so it is asked for only while the app is in front, and not while the
     * age check keeps it closed: its screen shows no message.
     */
    private suspend fun tellCutUploads(entry: AccountEntry) {
        foregroundFlow.first { it }
        if (ageModel.asks) withTimeoutOrNull(ageWaitMs) { ageModel.firstCheck() }
        combine(foregroundFlow, age) { front, age -> front && age.closed == null }.first { it }
        val cut = try {
            startCalls.takeCutUploads(entry.account)
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            // The account ended meanwhile.
            log("cut uploads not read: ${e.javaClass.simpleName}")
            return
        }
        UploadTexts.cut(cut)?.let(::post)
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

    fun submitCode(serverId: String, code: String) = loginCall(serverId) {
        val answer = try {
            it.account.submitTwoFactorCode(code)
            null
        } catch (e: FfiException) {
            e
        }
        it.codeSpentFlow.update { spent -> LoginRules.codeSpent(spent, answer?.let { e -> ErrorText.info(e).kind }) }
        if (answer != null) throw answer
    }

    fun reloadLoginOptions(serverId: String) =
        loginCall(serverId, showError = false) {
            var loaded = false
            try {
                it.account.reloadLoginOptions()
                loaded = true
            } finally {
                if (!loaded) it.optionsFailuresFlow.update { n -> n + 1 }
            }
        }

    /** Asks for a new e-mailed code; one request at a time (a double tap mails one code). */
    fun resendCode(serverId: String) {
        val entry = entry(serverId) ?: return
        if (!entry.resendingFlow.compareAndSet(expect = false, update = true)) return
        entry.errorFlow.value = null
        scope.launch {
            try {
                entry.account.resendEmailCode()
                entry.codeSpentFlow.value = false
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
        entry.codeSpentFlow.value = false
        scope.launch { entry.account.cancelLogin() }
    }

    /**
     * Starts a browser login with [service] (null: the server's web app) and opens it. Nothing while
     * one is pending: the second of a double tap, which would end the login whose page is open.
     */
    fun beginBrowserLogin(serverId: String, service: LoginService?) {
        val entry = entry(serverId) ?: return
        if (!browserPending(entry)) startBrowserLogin(entry, service)
    }

    /** "Continue from browser": the server's web app replaces the pending SAML login. */
    fun continueFromBrowser(serverId: String) {
        startBrowserLogin(entry(serverId) ?: return, null)
    }

    /** One start at a time. */
    private fun startBrowserLogin(entry: AccountEntry, service: LoginService?) {
        if (!entry.startingBrowser.compareAndSet(false, true)) return
        loginCall(entry.serverId) {
            try {
                val request = entry.account.beginBrowserLogin(service?.name)
                entry.lastLoginInBrowser = true
                entry.browserFlow.value = BrowserPending(
                    url = request.url,
                    service = service?.name,
                    offerContinue = service?.offerBrowserContinue == true,
                    sinceRevision = entry.account.state().revision,
                )
                browserOpenChannel.send(BrowserOpen(entry.serverId, request.url))
            } finally {
                entry.startingBrowser.set(false)
            }
        }
    }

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
        val left = pushTokens.leaving()
        // Without a token in hand (it could not be read yet) the server is told nothing.
        val reached = KeyRules.signedIn(entry.flows.state.value.phase)
        var confirmed = false
        scope.launch {
            try {
                entry.account.logout(false)
                confirmed = reached
            } catch (e: FfiException) {
                log("logout: ${e.javaClass.simpleName}")
                ErrorText.afterLogout(ErrorText.info(e))?.let(::post)
            } finally {
                left(confirmed)
                entry.signingOutFlow.value = false
                // Also of an account that never came to its session ([signedOut] is not called then).
                sweepEarlier()
            }
        }
    }

    /** Once after a sign-in while notifications are on, if the app never asked for the permission. */
    private fun askAfterSignIn() {
        val on = appSettings.value.notifications
        val mayAsk = push.configured && push.mayAsk()
        val asked = push.prefs.permissionAsked()
        if (PermissionRules.askAfterSignIn(on, mayAsk, asked)) {
            // Not over the terms of use: the ask waits for the acceptance (the channel keeps it
            // until an activity takes it).
            scope.launch {
                terms.first { PermissionRules.askAfterSignIn(on, mayAsk, asked, termsPending = it.pending) }
                askPermission()
            }
        }
    }

    companion object {
        /** A search is sent this long after the last keystroke. */
        const val SEARCH_PAUSE_MS = 300L

        /** How long after the process's start a push that cannot be read yet waits for the core's (Firebase gives each push 20 s). */
        const val SEEN_MS = 500L

        const val PUSH_START_WAIT_MS = 15_000L

        /** How long a share waits for the accounts of a process that just started to be restored. */
        const val SHARE_START_MS = 10_000L

        /** How long a tapped notification waits for its room to arrive in the account's list. */
        const val PUSH_ROOM_WAIT_MS = 15_000L

        /** How long a restored room may take until the viewer opens on its picture again ([reopen]). */
        const val REOPEN_MS = 15_000L

        /** How long the push token's start waits for the first answer of the age check. */
        const val AGE_WAIT_MS = 10_000L

        /** How long after the core's start the first activity of a process may still come. */
        const val ACTIVITY_WAIT_MS = 2_000L
    }
}
