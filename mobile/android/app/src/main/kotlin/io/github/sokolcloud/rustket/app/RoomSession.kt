package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.RoomFlows
import io.github.sokolcloud.rustket.ffi.Delivery
import io.github.sokolcloud.rustket.ffi.DiscussionDraft
import io.github.sokolcloud.rustket.ffi.DiscussionsPage
import io.github.sokolcloud.rustket.ffi.FileOptions
import io.github.sokolcloud.rustket.ffi.FilesPage
import io.github.sokolcloud.rustket.ffi.FilesQuery
import io.github.sokolcloud.rustket.ffi.LinkTarget
import io.github.sokolcloud.rustket.ffi.MembersPage
import io.github.sokolcloud.rustket.ffi.MembersQuery
import io.github.sokolcloud.rustket.ffi.MessageListKind
import io.github.sokolcloud.rustket.ffi.RoomDetails
import io.github.sokolcloud.rustket.ffi.FileToSend
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.ForwardedMessage
import io.github.sokolcloud.rustket.ffi.InviteLink
import io.github.sokolcloud.rustket.ffi.InviteOutcome
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.MemberAction
import io.github.sokolcloud.rustket.ffi.MessageAction
import io.github.sokolcloud.rustket.ffi.MessagePlace
import io.github.sokolcloud.rustket.ffi.MessageRow
import io.github.sokolcloud.rustket.ffi.NewDiscussion
import io.github.sokolcloud.rustket.ffi.Reveal
import io.github.sokolcloud.rustket.ffi.Room
import io.github.sokolcloud.rustket.ffi.RoomClosedReason
import io.github.sokolcloud.rustket.ffi.RoomNotificationsChanges
import io.github.sokolcloud.rustket.ffi.RoomObserver
import io.github.sokolcloud.rustket.ffi.RoomSettings
import io.github.sokolcloud.rustket.ffi.RoomSettingsChanges
import io.github.sokolcloud.rustket.ffi.RoomReading
import io.github.sokolcloud.rustket.ffi.RoomsQuery
import io.github.sokolcloud.rustket.ffi.SearchPage
import io.github.sokolcloud.rustket.ffi.SendAvailability
import io.github.sokolcloud.rustket.ffi.SendOptions
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.StartedDiscussion
import io.github.sokolcloud.rustket.ffi.Suggestions
import io.github.sokolcloud.rustket.ffi.TeamChannelsPage
import io.github.sokolcloud.rustket.ffi.ThreadFilter
import io.github.sokolcloud.rustket.ffi.ThreadListObserver
import io.github.sokolcloud.rustket.ffi.TimelineSnapshot
import io.github.sokolcloud.rustket.ffi.UnencryptedReason
import io.github.sokolcloud.rustket.ffi.UploadRow
import io.github.sokolcloud.rustket.ffi.WhoReacted
import java.io.File
import java.io.IOException
import java.time.ZoneId
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Job
import kotlinx.coroutines.cancel
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.conflate
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.filterNotNull
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull

/** The calls the app makes on an open room: the facade's `Room` ([FfiRoomHandle]), a fake in tests. */
interface RoomHandle {
    fun setVisible(visible: Boolean)

    /** A new viewing of the visible room, which nobody left: its unread divider stays (`Room.renew_viewing`). */
    fun renewViewing()

    /** Row [id] was on screen, drawn from a snapshot of [viewing] (`Room.message_shown`). */
    fun messageShown(id: String, viewing: ULong)

    suspend fun loadOlder(): Boolean

    /**
     * Sends [text] quoting the messages [quoting] (ids of sent rows of this room); the new row's id.
     * [alsoToRoom]: a thread's reply is shown in the room too (ignored on a room). [forwarding]:
     * messages of other rooms, each chosen with [forwardMessage]; [text] may be empty with them.
     * [onlyEncrypted]: refused (`EncryptionChanged`) when it would go out readable.
     */
    suspend fun send(
        text: String,
        quoting: List<String>,
        alsoToRoom: Boolean = false,
        forwarding: List<ForwardedMessage> = emptyList(),
        onlyEncrypted: Boolean = false,
    ): String

    /** [onlyEncrypted] as of [send]; refused so, the row stays as it is. */
    suspend fun retrySend(id: String, onlyEncrypted: Boolean = false)

    /** The person's yes to the question [why] the header shows (`Room.write_unencrypted`); refused when it is not the open one. */
    suspend fun writeUnencrypted(why: UnencryptedReason)

    fun discard(id: String)

    suspend fun markRead(includeThreads: Boolean)

    /** The room's draft as the core keeps it (empty: none). */
    suspend fun draft(): String

    /** Sets the room's draft in the core (empty clears it); the room list's mark follows. */
    fun setDraft(text: String)

    /**
     * What the person wrote in this room's thread [tmid], which is gone, now in front of the room's draft
     * (`Room.recover_thread`); null: nothing. [draft]: the thread's field; null: the core's draft of it.
     * [restored]: the field holds a saved state's text that was not compared with the core's draft.
     */
    suspend fun recoverThread(tmid: String, draft: String?, restored: Boolean): String?

    /** What the user may do with message [id] now, in menu order (`message_actions`). */
    suspend fun messageActions(id: String): List<MessageAction>

    /** Sets ([on]) or removes the user's reaction [reaction] on message [id]. */
    suspend fun react(id: String, reaction: String, on: Boolean)

    suspend fun whoReacted(id: String): WhoReacted

    suspend fun messageLink(id: String): String

    /** The text the edit field of message [id] starts with. */
    suspend fun editSource(id: String): String

    /** [base]: what the edit began with; null: replaces whatever is there. */
    suspend fun edit(id: String, text: String, base: String?)

    suspend fun deleteMessage(id: String)

    /** Pins ([pin]) or unpins message [id] for the room; answers once the server took it. */
    suspend fun pinMessage(id: String, pin: Boolean)

    /** Stars ([star]) message [id] for the user alone, or takes the star away. */
    suspend fun starMessage(id: String, star: Boolean)

    /** Marks the room unread from message [id] on (`Room.mark_unread`): the room is left without waiting for it. */
    suspend fun markUnread(id: String)

    /** Chooses message [id] to be sent into another room (`Room.forward_message`). */
    suspend fun forwardMessage(id: String)

    /** Follows ([follow] true) or unfollows the thread of message [id] (a parent's or a reply's id, or a thread's own). */
    suspend fun followThread(id: String, follow: Boolean)

    /** Opens the room's thread list of [filter] and [text] (`Room.thread_list`). */
    suspend fun threadList(filter: ThreadFilter, text: String, observer: ThreadListObserver): ThreadListHandle

    /** Sends the file at [path] as [name] (type [mime], or by the name's extension) with the message [text]; of a picture its [sides] as it is shown, when known; [readable]: the person agreed that it goes out readable in an encrypted room. The upload's id. */
    suspend fun sendFile(path: String, name: String, mime: String?, text: String?, sides: Pair<Int, Int>?, readable: Boolean): String

    /** Stops upload [id] and removes it from the list. */
    suspend fun cancelUpload(id: String)

    /** Sends the failed upload [id] again. */
    suspend fun retryUpload(id: String)

    /** Removes the failed upload [id] from the list. */
    fun discardUpload(id: String)

    /** The ids of the handle's uploads as last published (`Room.uploads()`). */
    fun uploadIds(): List<String>

    /** The room's id (`Room.rid`): what a handle opened from a target is. */
    fun rid(): String

    /** Joins the previewed room (`Room.join`), with the join code when the room asks for one. */
    suspend fun join(code: String?)

    /** Brings message [id] into this handle's timeline (`Room.reveal`): `Shown` once it is a published row. */
    suspend fun reveal(id: String, tsMs: Long?): Reveal

    /**
     * The timeline as the facade last published it (`Room.snapshot`): a page `load_older`
     * answered `true` for is in it, while the observer may get it a moment later.
     */
    fun snapshot(): TimelineSnapshot

    /** Where message [id] is shown: its thread, if any, and its time (`Room.locate`). */
    suspend fun locate(id: String): MessagePlace

    /** A page of the room's search for [text] from [offset] (`Room.search`, a room's handle only). */
    suspend fun search(text: String, offset: UInt): SearchPage

    /** What the room is (`Room.details`): answered from what the account holds, no request. */
    suspend fun details(): RoomDetails

    /** A page of the room's pinned, starred or mentioning messages (`Room.message_list`). */
    suspend fun messageList(kind: MessageListKind, offset: UInt): SearchPage

    /** A page of the room's files (`Room.files`). */
    suspend fun files(query: FilesQuery): FilesPage

    /** A page of the room's members (`Room.members`). */
    suspend fun members(query: MembersQuery): MembersPage

    /** A page of the room's discussions (`Room.discussions`). */
    suspend fun discussions(query: RoomsQuery): DiscussionsPage

    /** A page of the rooms of the team whose main room this is (`Room.team_channels`). */
    suspend fun teamChannels(query: RoomsQuery): TeamChannelsPage

    /** What the form of a discussion about message [id], or about none, starts with (`Room.discussion_draft`). */
    suspend fun discussionDraft(id: String?): DiscussionDraft

    /** Starts a discussion (`Room.create_discussion`): its room's id, once the room list shows it. */
    suspend fun createDiscussion(new: NewDiscussion): StartedDiscussion

    /** Favourites ([on]) or unfavourites the room (`Room.set_favorite`); answers once the room list shows it. */
    suspend fun setFavorite(on: Boolean)

    /** Changes the user's notification settings of the room (`Room.save_notifications`); answers once [details] shows it. */
    suspend fun saveNotifications(changes: RoomNotificationsChanges)

    /** Hides the room (`Room.hide`); answers once it is out of the room list. */
    suspend fun hide()

    /** Leaves the room (`Room.leave`); answers once it is out of the list and its handles ended. */
    suspend fun leave()

    /** Where the message quoted by row [id] lives when that is not this room (`Room.quote_target`). */
    suspend fun quoteTarget(id: String, quotedId: String): LinkTarget?

    /**
     * What the composer suggests for the token at [cursor] (UTF-16 units) of [text]
     * (`Room.suggest`); [askServer]: the second pass, which may ask the server.
     */
    suspend fun suggest(text: String, cursor: Int, askServer: Boolean): Suggestions?

    /** Runs the slash command [text] on the server (`Room.run_command`). */
    suspend fun runCommand(text: String)

    /** [action] on the member [userId] ([username]: the card's) of the room (`Room.member_action`). */
    suspend fun memberAction(userId: String, username: String, action: MemberAction)

    /** Reports message [id] to the moderators with [description] (`Room.report_message`). */
    suspend fun reportMessage(id: String, description: String)

    /** Reports the author of message [id] to the moderators with [description] (`Room.report_author`). */
    suspend fun reportAuthor(id: String, description: String)

    /** Adds the people [usernames] (1 to 50) to the room, one at a time (`Room.invite`). */
    suspend fun invite(usernames: List<String>): InviteOutcome

    /** The room's invite link (`Room.invite_link`): a secret, never written out. */
    suspend fun inviteLink(): InviteLink

    /** The room's settings form as the account holds the room (`Room.settings`, no request). */
    suspend fun settings(): RoomSettings

    /** Saves the fields given in [changes] (`Room.save_settings`): a write, sent once. */
    suspend fun saveSettings(changes: RoomSettingsChanges)

    /** Archives or unarchives the room (`Room.set_archived`). */
    suspend fun setArchived(archived: Boolean)

    /** Deletes the room for everyone (`Room.delete`): its handles end with `Gone` first. */
    suspend fun delete()

    /** Switches the room's end-to-end encryption on or off (`Room.set_encrypted`). */
    suspend fun setEncrypted(on: Boolean)

    /** Makes a new key for the room's encryption (`Room.reset_encryption_key`). */
    suspend fun resetEncryptionKey()

    /** Ends the handle: no callback starts afterwards; releases the object. */
    fun detach()
}

class FfiRoomHandle(private val room: Room) : RoomHandle {
    override fun setVisible(visible: Boolean) = room.setVisible(visible)

    override fun renewViewing() = room.renewViewing()

    override fun messageShown(id: String, viewing: ULong) = room.messageShown(id, viewing)

    override suspend fun loadOlder(): Boolean = room.loadOlder()

    override suspend fun send(
        text: String,
        quoting: List<String>,
        alsoToRoom: Boolean,
        forwarding: List<ForwardedMessage>,
        onlyEncrypted: Boolean,
    ): String = room.send(
        text,
        SendOptions(quoting = quoting, alsoToRoom = alsoToRoom, forwarding = forwarding, onlyEncrypted = onlyEncrypted),
    )

    override suspend fun retrySend(id: String, onlyEncrypted: Boolean) = room.retrySend(id, onlyEncrypted)

    override suspend fun writeUnencrypted(why: UnencryptedReason) = room.writeUnencrypted(why)

    override fun discard(id: String) = room.discard(id)

    override suspend fun markRead(includeThreads: Boolean) = room.markRead(includeThreads)

    override suspend fun draft(): String = room.draft()

    override fun setDraft(text: String) = room.setDraft(text)

    override suspend fun recoverThread(tmid: String, draft: String?, restored: Boolean): String? = room.recoverThread(tmid, draft, restored)

    override suspend fun messageActions(id: String): List<MessageAction> = room.messageActions(id)

    override suspend fun react(id: String, reaction: String, on: Boolean) = room.react(id, reaction, on)

    override suspend fun whoReacted(id: String): WhoReacted = room.whoReacted(id)

    override suspend fun messageLink(id: String): String = room.messageLink(id)

    override suspend fun editSource(id: String): String = room.editSource(id)

    override suspend fun edit(id: String, text: String, base: String?) = room.edit(id, text, base)

    override suspend fun deleteMessage(id: String) = room.deleteMessage(id)

    override suspend fun pinMessage(id: String, pin: Boolean) = room.pinMessage(id, pin)

    override suspend fun starMessage(id: String, star: Boolean) = room.starMessage(id, star)

    override suspend fun markUnread(id: String) = room.markUnread(id)

    override suspend fun forwardMessage(id: String) = room.forwardMessage(id)

    override suspend fun followThread(id: String, follow: Boolean) = room.followThread(id, follow)

    override suspend fun threadList(filter: ThreadFilter, text: String, observer: ThreadListObserver): ThreadListHandle =
        FfiThreadListHandle(room.threadList(filter, text, observer))

    override suspend fun sendFile(path: String, name: String, mime: String?, text: String?, sides: Pair<Int, Int>?, readable: Boolean): String =
        room.sendFile(FileToSend(path, name, mime, sides?.first?.toUInt(), sides?.second?.toUInt()), FileOptions(text = text, readable = readable))

    override suspend fun cancelUpload(id: String) = room.cancelUpload(id)

    override suspend fun retryUpload(id: String) = room.retryUpload(id)

    override fun discardUpload(id: String) = room.discardUpload(id)

    override fun uploadIds(): List<String> = room.uploads().map { it.id }

    override fun rid(): String = room.rid()

    override suspend fun join(code: String?) = room.join(code)

    override suspend fun reveal(id: String, tsMs: Long?): Reveal = room.reveal(id, tsMs)

    override fun snapshot(): TimelineSnapshot = room.snapshot()

    override suspend fun locate(id: String): MessagePlace = room.locate(id)

    override suspend fun search(text: String, offset: UInt): SearchPage = room.search(text, offset)

    override suspend fun details(): RoomDetails = room.details()

    override suspend fun messageList(kind: MessageListKind, offset: UInt): SearchPage = room.messageList(kind, offset)

    override suspend fun files(query: FilesQuery): FilesPage = room.files(query)

    override suspend fun members(query: MembersQuery): MembersPage = room.members(query)

    override suspend fun discussions(query: RoomsQuery): DiscussionsPage = room.discussions(query)

    override suspend fun teamChannels(query: RoomsQuery): TeamChannelsPage = room.teamChannels(query)

    override suspend fun discussionDraft(id: String?): DiscussionDraft = room.discussionDraft(id)

    override suspend fun createDiscussion(new: NewDiscussion): StartedDiscussion = room.createDiscussion(new)

    override suspend fun setFavorite(on: Boolean) = room.setFavorite(on)

    override suspend fun saveNotifications(changes: RoomNotificationsChanges) = room.saveNotifications(changes)

    override suspend fun hide() = room.hide()

    override suspend fun leave() = room.leave()

    override suspend fun quoteTarget(id: String, quotedId: String): LinkTarget? = room.quoteTarget(id, quotedId)

    override suspend fun suggest(text: String, cursor: Int, askServer: Boolean): Suggestions? =
        room.suggest(text, cursor.coerceAtLeast(0).toUInt(), askServer)

    override suspend fun runCommand(text: String) = room.runCommand(text)

    override suspend fun memberAction(userId: String, username: String, action: MemberAction) = room.memberAction(userId, username, action)

    override suspend fun reportMessage(id: String, description: String) = room.reportMessage(id, description)

    override suspend fun reportAuthor(id: String, description: String) = room.reportAuthor(id, description)

    override suspend fun invite(usernames: List<String>): InviteOutcome = room.invite(usernames)

    override suspend fun inviteLink(): InviteLink = room.inviteLink()

    override suspend fun settings(): RoomSettings = room.settings()

    override suspend fun saveSettings(changes: RoomSettingsChanges) = room.saveSettings(changes)

    override suspend fun setArchived(archived: Boolean) = room.setArchived(archived)

    override suspend fun delete() = room.delete()

    override suspend fun setEncrypted(on: Boolean) = room.setEncrypted(on)

    override suspend fun resetEncryptionKey() = room.resetEncryptionKey()

    override fun detach() {
        room.detach()
        room.close()
    }
}

/** Where an open room is. */
sealed interface RoomPhase {
    /** Waiting for the handle (or for the room list that says the room exists). */
    data object Opening : RoomPhase

    data object Open : RoomPhase

    /** The facade ended the room (`on_closed`), or it could not be opened: the screen leaves. */
    data class Closed(val why: LocalizedText) : RoomPhase
}

/** Where the list is asked to go. */
sealed interface ScrollTarget {
    /**
     * The row of message [id] at the top (the divider above it when it has one). [newViewing]:
     * a jump elsewhere in the room (a quote's message), so that the rows seen before it never
     * bracket the rows passed over ([RoomSession.beginJump]).
     */
    data class Row(val id: String, val newViewing: Boolean = false) : ScrollTarget

    /** The oldest loaded line at the top. */
    data object Oldest : ScrollTarget

    /** The newest message (the user's own, just sent). */
    data object Bottom : ScrollTarget
}

/** A request to scroll ([seq] tells two requests for one target apart). */
data class ScrollRequest(val target: ScrollTarget, val seq: Long)

/**
 * One room on screen: its `Room` handle, held from [start] until [close] (one handle per
 * room screen, across rotations: the session lives in [AppCore], not in the composition), its
 * timeline as a [TimelineView], its visibility and what it reports as shown.
 *
 * Visibility: the room is visible (`set_visible(true)`) only while the screen says it is on
 * screen ([screen]: [RoomPresence]) and the handle is open; it goes hidden at once otherwise.
 * Reports go only through a visible handle ([ShownReporter]), each with the `viewing` of the
 * snapshot its row was drawn from; when the snapshot drawn has another one, the rows on screen
 * are reported again, whatever the reason. An app-made jump ([beginJump], [endJump]) starts a
 * new viewing. A thread's session reports as a room's (the parent included):
 * the facade marks the thread read by itself once its newest reply was reported; the app never
 * calls `mark_read` on a thread. [screen], [layout],
 * [layoutGone], [pageIfNeeded] and the jump calls come from the main thread; the facade's
 * synchronous calls (`set_visible`, `message_shown`, `discard`) only queue a command and never
 * wait, and they are made under [lock], which [close] takes before it releases the handle.
 * Everything else runs on [scope] (the session's, ended by [close]) or, for a send, on
 * [appScope], so that leaving the room never cancels a send's answer.
 */
class RoomSession(
    val key: OpenRoom,
    private val scope: CoroutineScope,
    private val appScope: CoroutineScope,
    private val open: suspend (RoomObserver) -> RoomHandle,
    private val zone: () -> ZoneId,
    private val post: (LocalizedText) -> Unit,
    private val log: (String) -> Unit,
    /** What is typed in this room; the core's draft follows it (the room list's mark). */
    val composer: Composer = Composer(),
    /** How long typing pauses before the core's draft follows the field. */
    private val draftPauseMs: Long = DRAFT_PAUSE_MS,
    /** The signed-in user's name, whose mentions stand out. */
    private val me: () -> String? = { null },
    /** A thread's first move ([ThreadFocus]); a room's is [ThreadFocus.None]. */
    focus: ThreadFocus = ThreadFocus.None,
    /** Opens thread [tmid] of this room by its message [id] (a room's session only). */
    private val onOpenThread: (id: String, tmid: String, focus: ThreadFocus) -> Unit = { _, _, _ -> },
    /** A monotonic clock in milliseconds (the app's [AppCore.clock]): the menu's arming. */
    private val clock: () -> Long = { System.nanoTime() / 1_000_000 },
    /** Set on a thread's session: [open] opens the thread, and leaving cancels an open still under way. */
    val thread: OpenThread? = null,
    /** The account's staged copies of uploads: a copy goes once its row left this handle's list. */
    private val staged: StagedFiles = StagedFiles {},
    /** Stages a picked item within the server's limit (off the main thread; [Staging.stage]). */
    private val stage: suspend (PickedItem, Long?, () -> Boolean) -> StagedCopy = { _, _, _ -> throw IOException("no staging") },
    /** Deletes a staged copy's directory (off the main thread). */
    private val deleteCopy: (File) -> Unit = {},
    /**
     * A handle opened from a target before this session (`open_target`, [TargetSession]): the
     * session takes it instead of calling [open]; one it never took is detached by [close].
     */
    private val opened: OpenedHandle? = null,
    /** A notice that offers [UserAction] under its label (a failed reveal's Retry). */
    private val postAction: (LocalizedText, UserAction, LocalizedText) -> Unit = { t, _, _ -> post(t) },
    /** The facade's plain functions of the suggestions ([Suggester]). */
    suggestCalls: SuggestCalls = SuggestCalls.FFI,
    /** Marks the room while one of its commands runs ([runCommand]). */
    private val commandMark: CommandMark = CommandMark.NONE,
    /** [UploadKeeper.cancels]: the sheet's loop ends with a cancel of everything being sent. */
    uploadCancels: () -> Int = { 0 },
    /** [UploadKeeper.cancelAgain] of the room's account, for a file accepted after such a cancel with the room closed. */
    private val cancelUploads: suspend () -> Unit = {},
    /** [UploadKeeper.closed]: the sheet hands over no more files. */
    appClosed: () -> Boolean = { false },
    /** The account's suspension, which a reveal waits out ([show]). */
    private val suspension: Suspension = Suspension.NONE,
    /** The person marked the room unread: its screen goes back to the room list. */
    private val onMarkedUnread: () -> Unit = {},
    /** Says a sentence of this room also after it was left: on another screen it names the room. */
    postLeft: (LocalizedText) -> Unit = post,
) {
    private val flows = opened?.flows ?: RoomFlows()
    private val lock = Any()
    private var handle: RoomHandle? = null
    private var openedTaken = false
    private var closed = false
    private var wanted = false
    private var applied = false
    private var epoch: ULong? = null
    private var onScreen: Set<String> = emptySet()

    /** The list's top line, which shows a failed page, is laid out. */
    @Volatile private var topOnScreen = false
    private var drawnDivider: String? = null
    @Volatile private var list: ListMemory? = null
    private val reporter = ShownReporter(renew = { handle?.renewViewing() }) { id, viewing -> handle?.messageShown(id, viewing) }
    private val trigger = PagingTrigger()
    private val phaseFlow = MutableStateFlow<RoomPhase>(RoomPhase.Opening)
    private val viewFlow = MutableStateFlow(TimelineView.EMPTY)
    private val scrollFlow = MutableStateFlow<ScrollRequest?>(null)
    private val retryingFlow = MutableStateFlow<Set<String>>(emptySet())
    /** The reading state of the latest timeline ([noteReading]); null before the first. */
    private var reading: RoomReading? = null
    /**
     * Whether the room's short wait (catching up, asking the server) lasted
     * ([UnreadBarRules.waitMs]), or began while the bar was on screen: the bar shows it. Goes
     * into the view ([TimelineView.waitedLong]) with the view of the state it belongs to.
     */
    private var waitedLong = false
    private var waitJob: Job? = null
    private val draftReadFlow = MutableStateFlow(false)

    /** The core's draft is in the composer: a text put behind it now hides none. */
    val draftRead: StateFlow<Boolean> = draftReadFlow.asStateFlow()

    /** The core's draft as last set from here (or read); null until either. */
    private var draftCore: String? = null
    private val visibleFlow = MutableStateFlow(false)
    private val relayoutFlow = MutableStateFlow(0L)
    private val highlightFlow = MutableStateFlow<String?>(null)
    private var jump: Job? = null
    private var highlightJob: Job? = null
    /** Each mark of a row ([scrolled]) and the last one announced ([takeAnnouncement]). */
    private var markSeq = 0L
    private var announced = 0L
    /** The `reveal` under way ([show]) and its number: a newer one replaces it, and only its answer counts. */
    private var revealJob: Job? = null
    private var revealSeq = 0L
    private val revealingFlow = MutableStateFlow(false)

    /** What [revealing] stands for: a message being brought in ([show]), the jump to the first unread under way. */
    private var showing = false
    private var jumping: Job? = null

    /** The row a jump went to, to be read out ([takeAnnouncement]). */
    private val reachedFlow = MutableStateFlow<String?>(null)
    /** The timeline's place a `load_older` answered `true` for without moving it ([LoadMoreRules]). */
    private val stalledFlow = MutableStateFlow<String?>(null)
    private var seq = 0L
    /**
     * The reply a thread opened at ([ThreadFocus.Row]) while the list has not gone to it: no row
     * is reported meanwhile (the reporter is paused from the start), so that the newest replies
     * laid out first never count as seen ([focusReply]).
     */
    private var focusRow: String? = (focus as? ThreadFocus.Row)?.id
    private var focusRequest: ScrollRequest? = null
    private var focusJob: Job? = null
    private var focusComposer = focus == ThreadFocus.Composer

    init {
        if (focusRow != null) reporter.pause()
    }

    /**
     * The room was opened from a target ([opened]): it may be a room the account's list does
     * not have (a preview), so its screen does not wait for the list or leave when the list
     * lacks it.
     */
    val fromTarget: Boolean get() = opened != null

    /** The room is a preview now: the facade's header says the user is not a member. */
    val preview: Boolean get() = flows.timeline.value?.header?.send == SendAvailability.NotJoined

    /** Joining the room of a preview (the bar in place of the composer). */
    val joining = JoinAction(scope, { synchronized(lock) { handle.takeUnless { closed } } }, log)

    /** A thread's "Also send to channel" box. */
    val alsoSend = AlsoSendBox()

    /** Where this handle's uploads belong. */
    val place: UploadPlace get() = UploadPlace(key.rid, thread?.tmid)

    private val uploadBusyFlow = MutableStateFlow<Set<String>>(emptySet())
    private val uploadTriesFlow = MutableStateFlow<Map<String, Int>>(emptyMap())
    private val judgedFlow = MutableStateFlow(0L)

    /** How many of the handle's lists the staged copies were judged by (for tests). */
    internal val uploadsJudged: StateFlow<Long> = judgedFlow.asStateFlow()

    /** Uploads whose cancel or retry has not answered yet (their buttons are off). */
    val uploadBusy: StateFlow<Set<String>> = uploadBusyFlow.asStateFlow()

    /** How many retries of each upload answered: one refused at once leaves the upload as it was. */
    val uploadTries: StateFlow<Map<String, Int>> = uploadTriesFlow.asStateFlow()

    /** The camera's picture being taken, in its own staging directory; kept here across a rotation. */
    val cameraTarget = java.util.concurrent.atomic.AtomicReference<StagedCopy?>(null)

    /** The "Send files" sheet of this screen. */
    val sheet = SendSheet(
        scope = scope,
        sendScope = appScope,
        stage = stage,
        send = { copy, text, readable ->
            val h = synchronized(lock) { handle.takeUnless { closed } } ?: throw FfiException.UnknownRoom()
            h.sendFile(copy.file.absolutePath, copy.name, copy.mime, text, copy.sides, readable)
        },
        taken = { id, copy ->
            staged.sent(id, place, copy.dir)
            // As for an own text: its row shows below the list, the message comes at the list's end.
            request(ScrollTarget.Bottom)
        },
        problemOf = { e ->
            val header = flows.timeline.value?.header
            UploadText.of(ErrorText.info(e), header?.send, header?.uploadMaxBytes?.toSafeLong())
        },
        delete = deleteCopy,
        log = log,
        cancels = uploadCancels,
        withdraw = { id ->
            val h = synchronized(lock) { handle }
            val withdrawn = h != null && try {
                h.cancelUpload(id)
                true
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                log("upload withdraw: ${e.javaClass.simpleName}")
                // Not in the list any more: cancelled with the others already, or finished.
                e is FfiException.InvalidArgument
            }
            if (!withdrawn) cancelUploads()
        },
        appClosed = appClosed,
    )

    /** What the composer suggests while the user types (`@`, `#`, `:`, `/`); ends with the session. */
    val suggester = Suggester(
        scope = scope,
        handle = { synchronized(lock) { handle.takeUnless { closed } } },
        composer = composer,
        calls = suggestCalls,
        log = log,
    )

    /** What the user does with a message: the menu, reactions, who reacted, edit, delete, the link. */
    val actions = MessageActions(
        scope = scope,
        appScope = appScope,
        handle = { synchronized(lock) { handle.takeUnless { closed } } },
        composer = composer,
        post = { t -> if (!synchronized(lock) { closed }) post(t) },
        log = log,
        send = { flows.timeline.value?.header?.send },
        tell = postLeft,
        leave = { onMarkedUnread() },
        clock = clock,
    )

    /** A row's model and what it was built for. */
    private class Built(val revision: ULong, val name: String?, val model: MessageModel)

    /** Each row's model by id; only the view builder uses it. */
    private val models = HashMap<String, Built>()

    /** The rows the user asked to see more of ([showMore]), forgotten with the timeline. */
    private val openedFlow = MutableStateFlow<Set<String>>(emptySet())

    val phase: StateFlow<RoomPhase> = phaseFlow.asStateFlow()

    /** The latest timeline; null until the room is open. */
    val timeline: StateFlow<TimelineSnapshot?> get() = flows.timeline

    /** The handle's uploads as the facade lists them ([RoomFlows.uploads]); null until the first list. */
    val uploads: StateFlow<List<UploadRow>?> get() = flows.uploads

    /**
     * The list as drawn, computed off the main thread, with the unread bar's inputs judged
     * against it ([TimelineView.bar]): one value, so that no frame mixes two states.
     */
    val view: StateFlow<TimelineView> = viewFlow.asStateFlow()

    /** Where the list is asked to go; consumed by the screen ([scrolled]). */
    val scroll: StateFlow<ScrollRequest?> = scrollFlow.asStateFlow()

    /** Failed messages whose retry has not answered yet (their button is off). */
    val retrying: StateFlow<Set<String>> = retryingFlow.asStateFlow()

    /** Whether the room is visible to the facade now. */
    val visible: StateFlow<Boolean> = visibleFlow.asStateFlow()

    /**
     * Grows when the rows on screen are to be reported although the snapshot drawn stays the
     * same: the app held the reports back until now (a reply's focus that ended without a jump).
     */
    val relayout: StateFlow<Long> = relayoutFlow.asStateFlow()

    /** The row a jump went to, marked for a moment (as the desktop marks it). */
    val highlight: StateFlow<String?> = highlightFlow.asStateFlow()

    /** The row a jump went to, as [highlight] or the oldest one: read out once ([takeAnnouncement]). */
    val reached: StateFlow<String?> = reachedFlow.asStateFlow()

    /** The messages that failed to be sent, for a screen reader. */
    val failures = FailedSaid()

    /** A message is being brought into view ([show], [jumpToFirstUnread]): the screen shows a loading line at the top. */
    val revealing: StateFlow<Boolean> = revealingFlow.asStateFlow()

    /**
     * The place of the timeline (its epoch and oldest row) where a `load_older` answered `true`
     * without showing anything older: the top offers "Load older messages" there
     * ([LoadMoreRules.offer]).
     */
    val stalled: StateFlow<String?> = stalledFlow.asStateFlow()

    /** Opens the handle; [ready] waits until the room can be opened (its account's list knows it). */
    fun start(ready: suspend () -> Boolean) {
        scope.launch {
            if (!ready()) return@launch
            // A room's open runs to its end even when the room is left meanwhile: a handle it
            // brings is then detached at once rather than left behind. A thread's open (up to a
            // minute) ends with the session: Kotlin's cancellation leaves nothing open.
            if (thread != null) openHandle() else appScope.launch { openHandle() }
        }
        scope.launch {
            flows.closedReason.filterNotNull().first().let { reason ->
                phaseFlow.value = RoomPhase.Closed(closedText(reason))
            }
        }
        scope.launch {
            combine(flows.timeline.filterNotNull(), openedFlow) { snapshot, _ -> snapshot }.conflate().collect { snapshot ->
                val divider = synchronized(lock) {
                    val same = epoch == snapshot.epoch
                    if (epoch != null && !same) {
                        // A new timeline: nothing of it is on screen until its list is laid out.
                        onScreen = emptySet()
                        openedFlow.value = emptySet()
                    }
                    epoch = snapshot.epoch
                    drawnDivider = DividerRules.drawn(snapshot, drawnDivider, same)
                    // Judged on the view on screen, before the new one replaces it.
                    noteReading(snapshot.reading, barShown = viewFlow.value.bar(null, applied) != null)
                    drawnDivider
                }
                val built = TimelineView.of(snapshot, zone(), divider = divider, model = model(snapshot))
                // The bar's inputs as they are now, for the new view: what is on screen and
                // the wait go to the screen in the same value as the state they were judged by.
                synchronized(lock) {
                    viewFlow.value = withBar(built, waitedLong)
                    if (thread != null) alsoSend.observe(snapshot.thread?.alsoSendDefault)
                }
            }
        }
        scope.launch {
            // The copies of rows that left the list go (sent, cancelled, discarded, or gone with the
            // room), judged on the facade's list as last published, read after the mark.
            flows.uploads.filterNotNull().collect {
                val mark = staged.mark()
                val h = synchronized(lock) { handle.takeUnless { closed } } ?: return@collect
                val ids = try {
                    h.uploadIds()
                } catch (e: Exception) {
                    // Released meanwhile (the room left): nothing to judge.
                    log("uploads not read: ${e.javaClass.simpleName}")
                    return@collect
                }
                staged.listed(place, mark, ids)
                judgedFlow.value += 1
            }
        }
    }

    /** "Show more" on row [id]: its texts are drawn with the larger bounds, until the timeline is new. */
    fun showMore(id: String) = openedFlow.update { it + id }

    /**
     * The model of each row of [snapshot] ([MessageModels]), built again only for rows whose
     * revision (or the user's name) changed or that were opened ([showMore]); rows no longer there
     * are forgotten. Off the main thread, on the view builder's coroutine.
     */
    private fun model(snapshot: TimelineSnapshot): (MessageRow) -> MessageModel {
        val name = me()
        val opened = openedFlow.value
        val ids = snapshot.rows.mapTo(HashSet(snapshot.rows.size + 1)) { it.id }
        snapshot.thread?.parent?.let { ids += it.id }
        models.keys.retainAll(ids)
        return { row ->
            val kept = models[row.id]
            val open = row.id in opened
            if (kept != null && kept.revision == row.revision && kept.name == name && kept.model.opened == open) {
                kept.model
            } else {
                MessageModels.of(row, name, open).also { models[row.id] = Built(row.revision, name, it) }
            }
        }
    }

    /**
     * Under [lock]: the room's reading state is [next] ([barShown]: the bar was on screen before
     * it). A short wait counts as lasted at once when the bar was on screen (a bar that shows
     * stays while its reason changes, such as a catch-up at every reconnect); otherwise only
     * after [UnreadBarRules.waitMs] in it. The view on screen keeps its own value until the
     * view of [next] replaces it, so that the end of a wait never takes a bar away early.
     */
    private fun noteReading(next: RoomReading, barShown: Boolean) {
        if (next == reading) return
        reading = next
        waitJob?.cancel()
        waitJob = null
        val short = UnreadBarRules.shortWait(next)
        waitedLong = short && barShown
        if (short && !barShown) {
            waitJob = scope.launch {
                delay(UnreadBarRules.waitMs(next))
                synchronized(lock) {
                    if (reading == next) {
                        waitedLong = true
                        viewFlow.value = withBar(viewFlow.value, true)
                    }
                }
            }
        }
    }

    /**
     * Under [lock]: [view] with the bar's inputs judged against its own snapshot and the rows
     * on screen now, and [waited] ([TimelineView.waitedLong]); [view] itself when nothing
     * changes.
     */
    private fun withBar(view: TimelineView, waited: Boolean): TimelineView {
        val below = UnreadBarRules.firstBelow(view.snapshot, onScreen)
        val shown = UnreadBarRules.firstShown(view.snapshot, onScreen)
        if (below == view.firstBelow && shown == view.firstShown && waited == view.waitedLong) return view
        return view.copy(firstBelow = below, firstShown = shown, waitedLong = waited)
    }

    private suspend fun openHandle() {
        if (synchronized(lock) { closed }) return
        val h = try {
            if (opened != null) {
                synchronized(lock) {
                    if (closed || openedTaken) null else opened.handle.also { openedTaken = true }
                } ?: return
            } else {
                open(flows)
            }
        } catch (e: CancellationException) {
            throw e
        } catch (e: FfiException) {
            log("room open failed: ${e.javaClass.simpleName}")
            phaseFlow.value = RoomPhase.Closed(openFailure(ErrorText.info(e).kind, e))
            return
        }
        val keep = synchronized(lock) {
            if (closed) {
                false
            } else {
                handle = h
                applyVisible()
                true
            }
        }
        if (keep) {
            phaseFlow.value = RoomPhase.Open
            followDraft(h)
            focusRow?.let { focusReply(h, it) }
        } else {
            h.detach()
        }
    }

    /**
     * The core's draft of the room comes into an empty field (typed on another screen of this
     * process, or set by a restore), then the core's draft follows the field: the room list
     * shows its mark. Each change recomputes the room list, so the field's text goes to the core
     * when typing pauses ([draftPauseMs]), when the room is hidden (left, another screen over
     * it, the app in the background: [screen]) and when the session ends ([close]); an emptied
     * field (a send, cleared by hand) at once.
     */
    private fun followDraft(h: RoomHandle) {
        scope.launch {
            val kept = try {
                h.draft()
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                log("draft not read: ${e.javaClass.simpleName}")
                ""
            }
            composer.kept(kept)
            synchronized(lock) {
                if (draftCore == null) {
                    draftCore = kept
                    composer.told(kept)
                }
            }
            draftReadFlow.value = true
            // The draft, never a message's text being edited (it waits aside then).
            composer.state.map { it.draftText to it.sending }.distinctUntilChanged().collectLatest { (text, _) ->
                if (text.isNotEmpty()) delay(draftPauseMs)
                // Only the text this waited for: a newer one is on its way here with its own pause
                // (the field may change between this test and a second read, so the text is handed over).
                synchronized(lock) { if (composer.state.value.draftText == text) flushDraft(text) }
            }
        }
    }

    /**
     * Under [lock]: [text] (the field's text, unless the caller waited for one) goes to the core's
     * draft now, if it differs. Before the core's draft was read an empty field sends nothing (it
     * would clear a draft it never saw); a field with text wins over it anyway. Nor does the field
     * a send emptied: the core ends the draft with the message it takes, in one step, so that the
     * end of the process leaves the text as one of the two. [taken]: a command took the text.
     */
    private fun flushDraft(text: String = composer.state.value.draftText, taken: Boolean = false) {
        val h = handle ?: return
        val core = draftCore
        if (closed || text == core || text.isEmpty() && (core == null || composer.state.value.sending && !taken)) return
        draftCore = text
        composer.told(text)
        h.setDraft(text)
    }

    private fun openFailure(kind: ErrorKind, e: FfiException): LocalizedText = when {
        kind == ErrorKind.UnknownRoom -> text("mobile.room.closed_gone")
        kind == ErrorKind.NotSignedIn -> text("mobile.room.closed_signed_out")
        // A thread's refusal is its own sentence ("This message no longer exists.").
        thread != null -> ErrorText.room(e)
        else -> text("mobile.room.open_failed", "error" to ErrorText.room(e))
    }

    private fun closedText(reason: RoomClosedReason): LocalizedText = when (reason) {
        RoomClosedReason.GONE -> text("mobile.room.closed_gone")
        RoomClosedReason.SIGNED_OUT -> text("mobile.room.closed_signed_out")
        RoomClosedReason.THREAD_GONE -> ThreadRules.gone()
    }

    /** Under [lock]: tells the facade when the wanted visibility differs from what it was told. */
    private fun applyVisible() {
        val target = wanted && handle != null && !closed
        if (target == applied) return
        applied = target
        handle?.setVisible(target)
        reporter.shown(target)
        visibleFlow.value = target
    }

    /**
     * Under [lock]: the view on screen with where its first unread row is against the rows on
     * screen now; its [TimelineView.waitedLong] stays (only the view of a new state changes it).
     */
    private fun noteFirstBelow() {
        viewFlow.value = withBar(viewFlow.value, viewFlow.value.waitedLong)
    }

    /** What is typed now goes to the core's draft, without waiting for a pause. */
    fun tellDraft() = synchronized(lock) { flushDraft() }

    /**
     * What the person wrote in thread [tmid] of this room, which is gone, comes in front of the field and of the
     * core's draft ([RoomHandle.recoverThread]). False when the room is not open: nothing changed. [more] is asked once
     * the text was moved: what was typed behind [draft] since ([Composer.moved]).
     */
    suspend fun recoverThread(tmid: String, draft: String?, restored: Boolean, more: () -> String): Boolean {
        withTimeoutOrNull(DRAFT_WAIT_MS) { draftRead.first { it } } ?: return false
        val h = synchronized(lock) {
            flushDraft()
            handle.takeUnless { closed }
        } ?: return false
        val text = h.recoverThread(tmid, draft, restored)
        synchronized(lock) {
            val whole = (text.orEmpty() + more()).trim()
            if (whole.isEmpty()) return true
            composer.putInFront(whole)
            // Whether the core put it before a text typed meanwhile is not known: it is told the whole field.
            draftCore = null
            flushDraft()
        }
        return true
    }

    /** The room screen is on screen (on top, resumed, focused, uncovered) or not. Main thread. */
    fun screen(onScreen: Boolean) = synchronized(lock) {
        wanted = onScreen
        if (!onScreen) flushDraft()
        applyVisible()
    }

    /**
     * The message rows settled on screen now, laid out from the view of [epoch] and [viewing]
     * (its snapshot's, never a newer one's: rows may be missing between those on screen).
     * Main thread.
     */
    fun layout(rows: List<OnScreen>, epoch: ULong, viewing: ULong) = synchronized(lock) {
        // A list still drawn from the timeline before a new one is no report about the new one.
        if (closed || epoch != this.epoch) return@synchronized
        onScreen = rows.mapTo(HashSet()) { it.id }
        // The newest view may hold more than the one drawn, but with its number nothing between two rows of it.
        val loaded = viewFlow.value.takeIf { thread == null && it.epoch == epoch && it.viewing == viewing }?.snapshot?.rows
        reporter.layout(rows, viewing, loaded)
        noteFirstBelow()
    }

    /**
     * What the list of timeline [epoch] keeps between compositions (a rotation, another screen
     * over the room, the room back from under another on the stack): plain data that goes with
     * the session; a new timeline starts afresh. Asked for an [epoch] that is not this session's
     * view's (a frame still drawn with the view of the room on screen before), it is a memory of
     * its own that does not replace the kept one. Main thread.
     */
    fun listMemory(epoch: ULong): ListMemory {
        list?.takeIf { it.epoch == epoch }?.let { return it }
        val shown = viewFlow.value
        if (shown.snapshot != null && epoch != shown.epoch) return ListMemory(epoch)
        return ListMemory(epoch).also { list = it }
    }

    /** The collapsed rows of timeline [epoch] the user showed ([ListMemory.shown]). */
    fun shownRows(epoch: ULong): Set<String> = list?.takeIf { it.epoch == epoch }?.shown?.value ?: emptySet()

    /** The list that reported left the composition (a rotation, leaving the screen, a new timeline). */
    fun layoutGone() = synchronized(lock) {
        reporter.layoutGone()
        onScreen = emptySet()
        topOnScreen = false
    }

    /**
     * An app-made jump is about to move the list (to the bottom): until [endJump], what the
     * list lays out is not reported, and the rows passed over are never counted as seen.
     */
    fun beginJump() = synchronized(lock) {
        reporter.pause()
    }

    /**
     * The jump of [beginJump] ended with [rows] on screen (null when it did not end on a
     * layout): hidden and shown again, the facade starts a new viewing, and the layout of its
     * snapshot reports them.
     */
    fun endJump(rows: List<OnScreen>?, epoch: ULong) = synchronized(lock) {
        if (closed) return@synchronized
        // A jump ends a reply's focus: the list went to it, or the user went elsewhere.
        endFocus(restart = false)
        if (applied) {
            handle?.setVisible(false)
            handle?.setVisible(true)
        }
        val fresh = rows?.takeIf { epoch == this.epoch }
        onScreen = fresh?.mapTo(HashSet()) { it.id } ?: emptySet()
        reporter.restart(renewed = applied)
        noteFirstBelow()
    }

    /**
     * The top of the list is on screen ([topVisible]) in the view drawn from [drawn]: asks for
     * older messages once per reach. Judged against what is drawn: a page that arrived but is
     * not drawn yet asks nothing more.
     */
    fun pageIfNeeded(topVisible: Boolean, drawn: TimelineSnapshot?) {
        topOnScreen = topVisible
        val snapshot = drawn ?: return
        if (synchronized(lock) { closed || handle == null }) return
        if (trigger.shouldLoad(snapshot, topVisible)) loadOlder()
    }

    /**
     * `load_older` on [h]. A `true` that left the timeline's oldest row where it was (pages that
     * showed nothing, which the facade stops after a long run) offers "Load older messages" at
     * that place ([stalled]); the automatic trigger asks only once per oldest row. Its answer and,
     * after a `true`, the timeline that answer published (the paging loops judge on it).
     */
    private suspend fun older(h: RoomHandle): Pair<Boolean, TimelineSnapshot?> {
        // The observer's: one copy of the timeline per page (a lag only asks once more).
        val before = flows.timeline.value
        if (!h.loadOlder()) return false to null
        // The facade published the page's state before it answered.
        val after = published(h)
        stalledFlow.value = LoadMoreRules.stalled(before, after)
        return true to after
    }

    /** The timeline as the facade last published it ([RoomHandle.snapshot]); the observer's when the handle is gone. */
    private fun published(h: RoomHandle): TimelineSnapshot? = try {
        h.snapshot()
    } catch (e: Exception) {
        // Released meanwhile (the room left).
        log("snapshot not read: ${e.javaClass.simpleName}")
        flows.timeline.value
    }

    /** "Retry" under a failed page, "Load older messages"; also the trigger's call. */
    fun loadOlder() {
        val h = synchronized(lock) { handle.takeUnless { closed } } ?: return
        scope.launch {
            try {
                older(h)
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                // The timeline shows a failure (`history_error`); a released handle has nothing to show.
                log("load older failed: ${e.javaClass.simpleName}")
            }
        }
    }

    /**
     * Sends what [composer] holds (its text and quotes), if the room allows it ([send]). A quote
     * of a message above the loaded pages (kept across leaving the room or a restart) first
     * loads older pages until it is a row ([loadQuoted]): the facade quotes only those.
     * [drawn]: what the pressed button was drawn for; false when nothing was begun. [sealed]: the
     * closed lock was there at the tap ([EncryptionRules.sealed]), so the text never goes out readable.
     */
    fun send(
        composer: Composer,
        send: SendAvailability,
        drawn: ButtonDrawn = composer.state.value.button,
        sealed: Boolean = false,
    ): Boolean {
        val h = synchronized(lock) { handle.takeUnless { closed } } ?: return false
        val out = composer.begin(send, drawn) ?: return false
        val alsoToRoom = thread != null && alsoSend.tap()
        // The core ends only the very draft it is sent: not the start of this text, as it was at
        // the last pause. And a send that waits for a quote's page keeps the whole of it there.
        // And a command: its failure is told to a room that may be left by then.
        val command = out.text.startsWith("/")
        synchronized(lock) {
            val known = command && draftCore?.trim() == out.text
            if (!known && (command || out.quotes.isNotEmpty() || !draftCore.isNullOrEmpty())) flushDraft(out.text)
        }
        appScope.launch {
            if (sendText(h, composer, out, alsoToRoom, sealed)) {
                // No message ends its draft in the core. Now: once the room is left nobody could.
                // A failure makes the text the core's draft again (`Room.run_command`).
                synchronized(lock) { flushDraft(taken = true) }
                runCommand(h, composer, out.text)
            }
        }
        return true
    }

    /**
     * The send of [out]; true when the facade answered that it is a command (`CommandNotSent`)
     * and it quoted nothing: [runCommand] follows, the composer still sending. One typed under
     * the closed lock ([sealed]) is not run.
     */
    private suspend fun sendText(h: RoomHandle, composer: Composer, out: Outgoing, alsoToRoom: Boolean, sealed: Boolean): Boolean {
        try {
            try {
                loadQuoted(h, out.quotes)
            } finally {
                composer.lookingUp(false)
            }
            h.send(out.text, out.quoting, alsoToRoom, out.forwarding, onlyEncrypted = sealed)
            composer.sent()
            if (thread != null) alsoSend.sent(flows.timeline.value?.thread?.alsoSendDefault)
            // The own message, also when the list was scrolled up (as the desktop).
            request(ScrollTarget.Bottom)
        } catch (e: CancellationException) {
            // Not known to be refused: only that it was not sent.
            composer.refused(text("room_timeline.not_sent"))
            throw e
        } catch (e: FfiException) {
            val command = e is FfiException.Refused && e.refusal == Refusal.COMMAND_NOT_SENT && out.quotes.isEmpty()
            if (command && !sealed) return true
            log("send refused: ${e.javaClass.simpleName}")
            val now = published(h)
            composer.refused(
                if (command) SendText.sealedCommand(now?.header) else SendText.lessSecret(e, sealed) ?: SendText.failure(
                    e,
                    now?.header?.send,
                    quoting = out.quotes.isNotEmpty(),
                    quoteNotLoaded = QuoteRules.notLoaded(now, out.quotes),
                ),
            )
        } catch (e: Exception) {
            // The handle was released meanwhile (the room left or closed) or the call failed
            // otherwise: the text goes back into the field.
            log("send failed: ${e.javaClass.simpleName}")
            composer.refused(text("room_timeline.not_sent"))
        }
        return false
    }

    /**
     * Runs the [command] that `send` did not send (docs/mobile.md, "Running a slash
     * command"), once: never retried, and in the app's scope, so that leaving the room does not
     * stop it halfway with its text back in the field (a second send would run it twice). `Ok`
     * ends the send (the field emptied at its start); a refusal gives the text back with its
     * sentence; after a failure that may have come after the server ran it, the text comes back
     * with that warning; a call that never started (the room closed, the handle released) gives
     * it back as not sent. While it runs the room carries [commandMark] (an end of the room it
     * brings, `/leave`, is the user's own and says nothing), up to [COMMAND_END_MS] after an `Ok`.
     */
    private suspend fun runCommand(h: RoomHandle, composer: Composer, command: String) {
        commandMark.begin()
        try {
            h.runCommand(command)
        } catch (e: CancellationException) {
            commandMark.end(endedRoom = false)
            composer.refused(text("mobile.composer.command_may_have_run"))
            throw e
        } catch (e: Exception) {
            // Not run (a refusal, a closed room, a released handle), or not known to have run:
            // the text comes back with what happened ([SendText.commandFailure]).
            commandMark.end(endedRoom = false)
            log("command refused: ${e.javaClass.simpleName}")
            composer.refused(SendText.commandFailure(e, flows.timeline.value?.header?.send))
            // The core took the text back by itself, unseen here: it is told the whole field, so that a
            // field emptied right after is told too.
            synchronized(lock) { flushDraft() }
            return
        }
        composer.sent()
        // What the command posts (`/shrug`, `/me`): as after a send.
        request(ScrollTarget.Bottom)
        // The room's end that the command brought (`/leave`) may come after its answer.
        val ended = withTimeoutOrNull(COMMAND_END_MS) { flows.closedReason.filterNotNull().first() } != null
        commandMark.end(endedRoom = ended)
    }

    /**
     * Loads older pages while a quoted message of [quotes] may be above them ([QuoteRules.needsOlder]),
     * at most [JumpRules.MAX_PAGES], each time waiting for the page; stops at a failure, the
     * start of the room or the room left (the facade then says what it quotes).
     */
    private suspend fun loadQuoted(h: RoomHandle, quotes: List<QuoteDraft>) {
        if (quotes.isEmpty()) return
        var pages = 0
        // After a `true`: the timeline that answer published (the observer may get it later).
        var next: TimelineSnapshot? = null
        while (true) {
            if (synchronized(lock) { closed }) return
            // A page under way (the list reached its top) first comes in.
            val snapshot = next?.takeUnless { it.loadingBefore } ?: withTimeoutOrNull(PAGE_WAIT_MS) {
                flows.timeline.first { it == null || !it.loadingBefore }
            } ?: return
            next = null
            if (!QuoteRules.needsOlder(snapshot, quotes) || ++pages > JumpRules.MAX_PAGES) return
            // The composer says that the send waits for the pages (cleared by the caller).
            composer.lookingUp(true)
            val (loaded, after) = try {
                older(h)
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                log("quote: load older failed: ${e.javaClass.simpleName}")
                return
            }
            // `true`: on at once (a page may have shown nothing), judged on what it published; no
            // page came: the facade says what it quotes as things are.
            if (loaded) next = after else if (!awaitMoved(snapshot)) return
        }
    }

    /**
     * "Retry" of a failed message, "Send now" of a waiting one; one per message at a time, none while the
     * room's keys load ([EncryptionRules.held]). [sealed]: as of [send].
     */
    fun retrySend(id: String, sealed: Boolean = EncryptionRules.sealed(flows.timeline.value?.header)) {
        if (EncryptionRules.held(flows.timeline.value?.header?.send)) return
        val h = synchronized(lock) { handle.takeUnless { closed } } ?: return
        var taken = false
        retryingFlow.update { if (id in it) it else it + id.also { taken = true } }
        if (!taken) return
        appScope.launch {
            try {
                val before = published(h)
                h.retrySend(id, onlyEncrypted = sealed)
                // The facade published the retry before it answered.
                val after = published(h)
                if (before != null && after != null) failures.retried(id, before, after)
            } catch (e: CancellationException) {
                throw e
            } catch (e: FfiException) {
                log("retry refused: ${e.javaClass.simpleName}")
                // A row that went out meanwhile (no longer failed) has nothing to say.
                if (RetryRules.stillFailed(flows.timeline.value, id)) {
                    post(SendText.retryRefused(e, flows.timeline.value?.header, sealed))
                }
            } catch (e: Exception) {
                log("retry failed: ${e.javaClass.simpleName}")
            } finally {
                retryingFlow.update { it - id }
            }
        }
    }

    private val agreeingFlow = MutableStateFlow(false)

    /** A yes to the question has not answered yet (its button is off). */
    val agreeing: StateFlow<Boolean> = agreeingFlow.asStateFlow()

    /**
     * "Write unencrypted" under the question [why], which the person saw; [then] once the facade
     * took it. A question that is not open any more is said, and nothing changed.
     */
    fun writeUnencrypted(why: UnencryptedReason, then: () -> Unit = {}) {
        val h = synchronized(lock) { handle.takeUnless { closed } } ?: return
        if (!agreeingFlow.compareAndSet(expect = false, update = true)) return
        appScope.launch {
            try {
                h.writeUnencrypted(why)
                then()
            } catch (e: CancellationException) {
                throw e
            } catch (e: FfiException) {
                log("write unencrypted refused: ${e.javaClass.simpleName}")
                post(SendText.failure(e, flows.timeline.value?.header?.send))
            } catch (e: Exception) {
                log("write unencrypted failed: ${e.javaClass.simpleName}")
            } finally {
                agreeingFlow.value = false
            }
        }
    }

    /** "Discard" of a failed message. */
    fun discard(id: String) = synchronized(lock) {
        if (!closed) handle?.discard(id)
    }

    /** "Cancel" of an upload of the strip: nothing changes before the facade's list does. */
    fun cancelUpload(id: String) = uploadCall(id, "cancel") { it.cancelUpload(id) }

    /** "Retry" of a failed upload. */
    fun retryUpload(id: String) = uploadCall(id, "retry") {
        try {
            it.retryUpload(id)
        } finally {
            uploadTriesFlow.update { tries -> tries + (id to (tries[id] ?: 0) + 1) }
        }
    }

    /** "Discard" of a failed upload. */
    fun discardUpload(id: String) = synchronized(lock) {
        if (!closed) handle?.discardUpload(id)
    }

    /** One call on upload [id] at a time; a refusal is said, an id the list no longer holds (it finished meanwhile) is not. */
    private fun uploadCall(id: String, what: String, call: suspend (RoomHandle) -> Unit) {
        val h = synchronized(lock) { handle.takeUnless { closed } } ?: return
        var taken = false
        uploadBusyFlow.update { if (id in it) it else it + id.also { taken = true } }
        if (!taken) return
        appScope.launch {
            try {
                call(h)
            } catch (e: CancellationException) {
                throw e
            } catch (e: FfiException) {
                log("upload $what refused: ${e.javaClass.simpleName}")
                if (e !is FfiException.InvalidArgument && !synchronized(lock) { closed }) {
                    val asks = flows.uploads.value?.any { it.id == id && it.asks } == true
                    post(UploadText.callRefusal(e, flows.timeline.value?.header?.send, asks))
                }
            } catch (e: Exception) {
                log("upload $what failed: ${e.javaClass.simpleName}")
            } finally {
                uploadBusyFlow.update { it - id }
            }
        }
    }

    /**
     * "Mark read" of the unread bar. Without threads, as the desktop's bar: the phone cannot
     * show them, and nothing not on screen is marked read. The facade then waits for nothing
     * until the room's last seen time changes, and says so (`reading`): the bar goes.
     */
    fun markRead() {
        val h = synchronized(lock) { handle.takeUnless { closed } } ?: return
        scope.launch {
            try {
                h.markRead(false)
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                log("mark read failed: ${e.javaClass.simpleName}")
                // A released handle (the room left meanwhile) has nothing to say.
                if (e is FfiException) post(ErrorText.room(e))
            }
        }
    }

    /**
     * "Jump to the first unread": loads older pages while the first unread may be older than
     * them (`OlderMessages`, the guide's row (b)), each time waiting for the page to arrive,
     * then asks the list to show the facade's first unread row (or the oldest row when it names
     * none). One jump at a time; [cancelJump] (the user scrolls) ends it. The loading line shows
     * meanwhile ([revealing]); a page that does not come, or none of [JumpRules.MAX_PAGES] with
     * the row, is said.
     */
    fun jumpToFirstUnread() {
        val h = synchronized(lock) { handle.takeUnless { closed } } ?: return
        if (jump?.isActive == true) return
        val job = scope.launch(start = CoroutineStart.LAZY) launch@{
            var pages = 0
            var next: TimelineSnapshot? = null
            while (true) {
                // No page in flight, and the first page in (or failed: the jump then shows what
                // there is); after a `true`, what that answer published.
                val snapshot = next?.takeUnless { it.loadingBefore } ?: flows.timeline.first {
                    it != null && !it.loadingBefore && (it.firstPageLoaded || it.historyError != null)
                } ?: return@launch
                next = null
                when (val step = JumpRules.next(snapshot)) {
                    is JumpStep.ScrollTo -> {
                        request(ScrollTarget.Row(step.id))
                        return@launch
                    }
                    JumpStep.Oldest -> {
                        request(ScrollTarget.Oldest)
                        return@launch
                    }
                    JumpStep.LoadOlder -> {
                        if (++pages > JumpRules.MAX_PAGES) {
                            post(text("room_timeline.jump_not_loaded"))
                            return@launch
                        }
                        val (loaded, after) = try {
                            older(h)
                        } catch (e: CancellationException) {
                            throw e
                        } catch (e: Exception) {
                            ensureActive()
                            log("jump: load older failed: ${e.javaClass.simpleName}")
                            // A released handle (the room left meanwhile) has nothing to say.
                            if (e is FfiException) sayPageFailed(h)
                            return@launch
                        }
                        // Cancelled while the page came: no further one, and nothing is said.
                        ensureActive()
                        // `true`: on at once, also when the page showed nothing (the loop ends by
                        // `has_more_before`); `false`: a page was loading already, or the start
                        // was reached.
                        if (loaded) {
                            next = after
                        } else if (!awaitMoved(snapshot)) {
                            sayPageFailed(h)
                            return@launch
                        }
                    }
                }
            }
        }
        jump = job
        synchronized(lock) {
            jumping = job
            noteRevealing()
        }
        job.invokeOnCompletion {
            synchronized(lock) {
                if (jumping === job) {
                    jumping = null
                    noteRevealing()
                }
            }
        }
        job.start()
    }

    /** A jump's page did not come: said, unless the top line on screen says the same (published before the answer). */
    private fun sayPageFailed(h: RoomHandle) {
        if (topOnScreen && published(h)?.historyError != null) return
        post(text("room_timeline.history_failed"))
    }

    /** Under [lock]: the loading line follows what brings a message into view. */
    private fun noteRevealing() {
        revealingFlow.value = showing || jumping != null
    }

    /**
     * Shows message [id] on this handle ([tsMs]: its time, when known; a link has none):
     * `reveal` pages back until it is a row; on `Shown` the list goes to it once, as a new
     * viewing, and marks it ([scrolled]); otherwise a notice says why ([ShowRules.after]). The
     * loading line shows meanwhile ([revealing]) and the screen stays usable. A newer request
     * replaces this one (the facade answers the older `Cancelled`, and a late answer of it is
     * ignored); the session's end cancels it, and so does another room over this one. Asked
     * while the account is suspended, or cut by that, it goes on after the resume ([revealed]).
     * Nothing of it is saved. [replyIn]: the thread of a reply looked for in the room ([ShowRules.after]).
     */
    fun show(id: String, tsMs: Long?, replyIn: String? = null) {
        val job = synchronized(lock) {
            if (closed) return
            revealJob?.cancel()
            val n = ++revealSeq
            showing = true
            noteRevealing()
            scope.launch(start = CoroutineStart.LAZY) { reveal(n, id, tsMs, replyIn) }.also { job ->
                revealJob = job
                job.invokeOnCompletion {
                    synchronized(lock) {
                        if (revealSeq == n) {
                            showing = false
                            noteRevealing()
                        }
                    }
                }
            }
        }
        job.start()
    }

    private suspend fun reveal(n: Long, id: String, tsMs: Long?, replyIn: String?) {
        phase.first { it != RoomPhase.Opening }
        val h = synchronized(lock) { handle.takeUnless { closed } } ?: return
        val outcome = try {
            ShowRules.Outcome.Answer(revealed(h, id, tsMs))
        } catch (e: CancellationException) {
            throw e
        } catch (e: FfiException) {
            log("reveal ended: ${e.javaClass.simpleName}")
            ShowRules.Outcome.Failed(ErrorText.info(e))
        } catch (e: Exception) {
            // The handle was released meanwhile (the room left).
            log("reveal failed: ${e.javaClass.simpleName}")
            return
        }
        synchronized(lock) {
            // A newer request took over (or the room was left): this answer is not shown.
            if (closed || n != revealSeq) return
            when (val step = ShowRules.after(outcome, ofThread = replyIn != null)) {
                ShowStep.Scroll -> request(ScrollTarget.Row(id, newViewing = true))
                is ShowStep.Tell -> if (step.retry) {
                    postAction(step.text, UserAction.Show(key, thread?.tmid ?: replyIn, id, tsMs), text("room_panel.retry"))
                } else {
                    post(step.text)
                }
                ShowStep.Quiet -> Unit
            }
        }
    }

    /**
     * `reveal` on [h], asked again when a suspension answered it (`NotConnected`), once that is
     * over; within [ShowRules.SUSPENDED_WAIT_MS] in all.
     */
    private suspend fun revealed(h: RoomHandle, id: String, tsMs: Long?): Reveal {
        val end = clock() + ShowRules.SUSPENDED_WAIT_MS
        var again = true
        while (true) {
            withTimeoutOrNull(end - clock()) { suspension.ended() }
            try {
                return h.reveal(id, tsMs)
            } catch (e: FfiException.NotConnected) {
                // The suspension may be over already: then once more.
                val lasts = suspension.lasts()
                if (clock() >= end || !lasts && !again) throw e
                again = lasts
            }
        }
    }

    /**
     * Where message [id] is shown (`Room.locate` on this handle, once it is open): its thread, if
     * any, and its time. Runs in the caller's coroutine (cancelling it stops the request); throws
     * the facade's error, `UnknownRoom` when the handle will not be open.
     */
    suspend fun locate(id: String): MessagePlace {
        phase.first { it != RoomPhase.Opening }
        val h = synchronized(lock) { handle.takeUnless { closed } } ?: throw FfiException.UnknownRoom()
        return h.locate(id)
    }

    /** Whether threads are on, by the room's header; true while there is none. */
    suspend fun hasThreads(): Boolean {
        phase.first { it != RoomPhase.Opening }
        val h = synchronized(lock) { handle.takeUnless { closed } } ?: return true
        return published(h)?.header?.threads ?: true
    }

    /**
     * Whether row [id], which a jump [reached], is to be announced (TalkBack reads the row once):
     * true once per jump, not again after a rotation. Main thread.
     */
    fun takeAnnouncement(id: String): Boolean = synchronized(lock) {
        if (reachedFlow.value != id || announced == markSeq) return@synchronized false
        announced = markSeq
        true
    }

    /**
     * The room went under another one on the stack: what it started stops (a reveal, the jump to
     * the first unread, a reply's focus paging), a scroll not done yet is dropped and the loading
     * line goes, so that Back shows the room as the user left it.
     */
    fun hidden() = synchronized(lock) {
        revealJob?.cancel()
        revealJob = null
        // A late answer of the reveal is not shown.
        revealSeq++
        showing = false
        jumping = null
        noteRevealing()
        jump?.cancel()
        endFocus(restart = true)
        scrollFlow.value = null
    }

    /** The user scrolls: a jump still paging stops. */
    fun cancelJump() {
        jump?.cancel()
    }

    private fun request(target: ScrollTarget) = synchronized(lock) {
        if (closed) return@synchronized
        // A request of its own replaces the focused reply's: that focus ends here.
        if (focusRequest != null) endFocus(restart = true)
        scrollFlow.value = ScrollRequest(target, ++seq)
    }

    /** The screen scrolled where [request] asked (or gave up); a jump to a row marks it for a moment. */
    fun scrolled(request: ScrollRequest, reached: Boolean = true) {
        if (!scrollFlow.compareAndSet(request, null)) return
        // The list could not go to the focused reply: it shows the newest replies, reported now.
        if (!reached) synchronized(lock) { if (request == focusRequest) endFocus(restart = true) }
        if (!reached) return
        val marked = (request.target as? ScrollTarget.Row)?.id
        // The oldest row is read out as any row a jump went to, but not marked.
        val row = marked ?: if (request.target == ScrollTarget.Oldest) viewFlow.value.oldest ?: return else return
        highlightJob?.cancel()
        synchronized(lock) { markSeq++ }
        highlightFlow.value = marked
        reachedFlow.value = row
        highlightJob = scope.launch {
            delay(HIGHLIGHT_MS)
            reachedFlow.compareAndSet(row, null)
            if (marked != null) highlightFlow.compareAndSet(marked, null)
        }
    }

    /** Opens thread [tmid] of this room by its message [id] ("Reply in thread", a summary, "Replied in a thread", the button). */
    fun openThread(id: String, tmid: String, focus: ThreadFocus) = onOpenThread(id, tmid, focus)

    /** A page of the room's search (`Room.search`), once the handle is open; `UnknownRoom` after it closed. */
    suspend fun search(text: String, offset: UInt): SearchPage = withHandle { it.search(text, offset) }

    /**
     * The room's handle as it is now, null while it is not open (opening, closed): what a write the
     * user started from a screen over this room runs on ([AppCore.liveHandle]); the write is not
     * stopped when the session closes meanwhile (the facade carries it to its end).
     */
    fun liveHandle(): RoomHandle? = synchronized(lock) { handle.takeUnless { closed } }

    /** [block] on the room's handle, once it is open; `UnknownRoom` when it will not be (it could not be opened, or closed). */
    suspend fun <T> withHandle(block: suspend (RoomHandle) -> T): T {
        phase.first { it != RoomPhase.Opening }
        val h = synchronized(lock) { handle.takeUnless { closed } } ?: throw FfiException.UnknownRoom()
        return block(h)
    }

    /**
     * What opens the room's thread lists, once the room's handle is open (a room's session
     * only); throws `UnknownRoom` when it will not be (the room could not be opened, or left).
     */
    suspend fun listOpener(): ThreadListOpener {
        phase.first { it != RoomPhase.Opening }
        val h = synchronized(lock) { handle.takeUnless { closed } } ?: throw FfiException.UnknownRoom()
        return ThreadListOpener { filter, text, observer -> h.threadList(filter, text, observer) }
    }

    /** The thread's bell (a thread's session only): follows ([on]) or unfollows it, by its own id. */
    fun followThread(on: Boolean) {
        val tmid = flows.timeline.value?.thread?.tmid ?: thread?.tmid ?: return
        actions.follow(tmid, tmid, on)
    }

    /** "Reply in thread" opened this thread: true once, when the composer should take the focus. */
    fun takeComposerFocus(): Boolean = synchronized(lock) { focusComposer.also { focusComposer = false } }

    /**
     * A thread opened at reply [id] ([ThreadFocus.Row]): once the first page is in, older pages
     * are loaded while the reply is not among the rows and the thread has older replies, each
     * time waiting for the page; then the list is asked to go to it as a new viewing (its
     * [endJump] ends the focus). A failed page (a rate limit included), the start of the thread
     * without the reply, [JumpRules.MAX_PAGES] pages or the user taking the list ([cancelJump])
     * end the focus where the list is, at the newest replies: rows are reported from then on.
     */
    private fun focusReply(h: RoomHandle, id: String) {
        val job = scope.launch {
            var found = false
            try {
                found = pageTo(h, id)
            } finally {
                if (!found) synchronized(lock) { endFocus(restart = true) }
            }
        }
        synchronized(lock) {
            if (focusRow == null) {
                job.cancel()
                return
            }
            focusJob = job
            // The user taking the list ([cancelJump]) ends it.
            jump = job
        }
    }

    /** Pages until reply [id] is a row and asks the list to go there; false when it ends without. */
    private suspend fun pageTo(h: RoomHandle, id: String): Boolean {
        var pages = 0
        var next: TimelineSnapshot? = null
        while (true) {
            val snapshot = next?.takeUnless { it.loadingBefore } ?: flows.timeline.first {
                it != null && !it.loadingBefore && (it.firstPageLoaded || it.historyError != null)
            } ?: return false
            next = null
            if (snapshot.rows.any { it.id == id }) {
                return synchronized(lock) {
                    if (closed || focusRow != id) return@synchronized false
                    val r = ScrollRequest(ScrollTarget.Row(id, newViewing = true), ++seq)
                    focusRequest = r
                    scrollFlow.value = r
                    true
                }
            }
            if (snapshot.historyError != null || !snapshot.hasMoreBefore || ++pages > JumpRules.MAX_PAGES) return false
            val (loaded, after) = try {
                older(h)
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                log("focus: load older failed: ${e.javaClass.simpleName}")
                return false
            }
            // `true`: on at once, also when the page showed nothing, judged on what it published.
            if (loaded) next = after else if (!awaitMoved(snapshot)) return false
        }
    }

    /** After a `load_older` that answered `false`: whether the timeline moved from [before] within a short wait (a page that was already loading). */
    private suspend fun awaitMoved(before: TimelineSnapshot): Boolean =
        withTimeoutOrNull(BUSY_WAIT_MS) { flows.timeline.first { it != null && JumpRules.moved(before, it) } } != null

    /**
     * Under [lock]: a reply's focus ends; [restart]: without a jump of the list (the reply not
     * found, or the list could not go to it), so the rows on screen are reported from now on.
     */
    private fun endFocus(restart: Boolean) {
        if (focusRow == null) return
        focusRow = null
        focusRequest = null
        focusJob?.cancel()
        focusJob = null
        if (!restart || closed) return
        reporter.restart()
        // The screen lays out again and reports what is on screen.
        if (applied) relayoutFlow.value += 1
    }

    /** Whether a reply's focus still holds the reports back (for tests). */
    internal val focusing: Boolean get() = synchronized(lock) { focusRow != null }

    /** Ends the handle (once) and the session's work. */
    fun close() {
        val h = synchronized(lock) {
            if (closed) return
            // The room is left: an unchanged edit goes with it, a changed one waits in the room's
            // composer (left by a link or a notification, nobody was asked); what was typed goes
            // to the core now.
            if (!EditRules.keptOnLeave(composer.state.value)) composer.cancelEdit()
            flushDraft()
            closed = true
            applied = false
            visibleFlow.value = false
            // A handle opened from a target that the session never took goes too.
            val untaken = opened?.handle?.takeUnless { openedTaken }
            openedTaken = true
            handle.also { handle = null } ?: untaken
        }
        actions.close()
        sheet.close()
        suggester.close()
        h?.detach()
        scope.cancel()
    }

    internal companion object {
        const val PAGE_WAIT_MS = 10_000L
        const val BUSY_WAIT_MS = 2_000L
        const val HIGHLIGHT_MS = 3_000L
        const val DRAFT_PAUSE_MS = 500L
        /** How long the text of a gone thread waits for the room's draft to be read. */
        const val DRAFT_WAIT_MS = 10_000L
        /** How long after a command's `Ok` the room's end is still taken as the command's own. */
        const val COMMAND_END_MS = 2_000L
    }
}

/**
 * The mark of a room while one of its commands runs, as the Leave action marks it ([AppCore]):
 * the room's end meanwhile is the user's own (`/leave`) and says nothing.
 */
interface CommandMark {
    fun begin()

    /** The command answered; [endedRoom]: the facade ended the room with it (or right after its `Ok`). */
    fun end(endedRoom: Boolean)

    companion object {
        val NONE: CommandMark = object : CommandMark {
            override fun begin() {}

            override fun end(endedRoom: Boolean) {}
        }
    }
}

/** Whether a row that failed or waits still does. */
object RetryRules {
    fun stillFailed(snapshot: TimelineSnapshot?, id: String): Boolean =
        snapshot?.rows?.firstOrNull { it.id == id }?.delivery.let { it is Delivery.Failed || it is Delivery.Waiting }
}
