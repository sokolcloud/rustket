package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.ArchiveAction
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.MessageListKind
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.RoomDetails
import io.github.sokolcloud.rustket.ffi.RoomEncryption
import io.github.sokolcloud.rustket.ffi.RoomKind
import io.github.sokolcloud.rustket.ffi.RoomNotifications
import io.github.sokolcloud.rustket.ffi.RoomNotificationsChanges
import io.github.sokolcloud.rustket.ffi.VideoCallOffer
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

/** What the user can do with a room from its details or the room list ([RoomDetails.actions]). */
enum class RoomAction {
    FAVORITE,
    UNFAVORITE,
    HIDE,
    LEAVE,
    ARCHIVE,
    UNARCHIVE,
    DELETE,

    /** The room's end-to-end encryption on, off, and a new key for it (from `RoomHeader.encryption`). */
    ENABLE_ENCRYPTION,
    DISABLE_ENCRYPTION,
    RESET_ROOM_KEY,
}

/** An entry of the details screen: a list over the details, or one of the room's own screens. */
enum class DetailsEntry {
    CALL,
    MEMBERS,
    PINNED,
    STARRED,
    MENTIONS,
    FILES,
    THREADS,
    DISCUSSIONS,
    CHANNELS,
    SEARCH,
    NOTIFICATIONS,
}

/**
 * The details screen's state: the room's record as the facade last answered it ([details], null
 * before the first answer), [error] the reading's failure (with Retry), [busy] the action running
 * on the room (from this screen or another), [failure] the sentence of this screen's last action
 * that failed, where the screen shows it itself (the room list's sheet: a notice would be under it),
 * [pending] the changes of the room's notification settings on their way.
 */
data class DetailsState(
    val details: RoomDetails? = null,
    val error: LocalizedText? = null,
    val busy: RoomAction? = null,
    val failure: LocalizedText? = null,
    val pending: RoomNotificationsChanges = RoomNotificationsChanges(),
) {
    /** The room's notification settings as shown: what it holds with the changes on their way; null where they are not offered. */
    val notifications: RoomNotifications? get() = details?.notifications?.let { NotifyRules.over(it, pending) }

    // The room's name and texts are never written out.
    override fun toString(): String = "DetailsState(details=${details != null}, error=${error != null}, busy=$busy, failure=${failure != null})"
}

/**
 * The rooms' actions under way, by room: one at a time per room, whichever screen started it (the
 * details, the room list's sheet); an action outlives the screen that started it.
 */
class RoomActionGate {
    private val flow = MutableStateFlow<Map<OpenRoom, RoomAction>>(emptyMap())

    /** The action under way on [room], null when none. */
    fun busy(room: OpenRoom): Flow<RoomAction?> = flow.map { it[room] }.distinctUntilChanged()

    /** Takes [room] for [action]; false while another action of it runs. */
    fun begin(room: OpenRoom, action: RoomAction): Boolean {
        var taken = false
        flow.update {
            taken = room !in it
            if (taken) it + (room to action) else it
        }
        return taken
    }

    fun end(room: OpenRoom) = flow.update { it - room }
}

object DetailsRules {
    /** The partner of a one-to-one direct message: the screen shows their card in place of the room's texts. */
    fun partner(d: RoomDetails): String? = d.dmUsername?.takeIf { it.isNotEmpty() }

    /**
     * The entries, in order, as the desktop's: the video call where the room has them ([call], the
     * header's offer, also one that is not available now), the members (not of a one-to-one direct message),
     * the pinned and starred messages, the mentions (not in a direct message, of two or more),
     * the files, and the thread list and the search where the room's top bar has them
     * ([threads], [search]), a preview too: a public room's stars and mentions exist; the
     * discussions and a team's rooms where the facade says the room has them; then the
     * notification settings where the facade offers them (not in a preview).
     */
    fun entries(d: RoomDetails, threads: Boolean, search: Boolean, call: VideoCallOffer?): List<DetailsEntry> = buildList {
        if (call != null) add(DetailsEntry.CALL)
        if (partner(d) == null) add(DetailsEntry.MEMBERS)
        add(DetailsEntry.PINNED)
        add(DetailsEntry.STARRED)
        if (d.kind != RoomKind.Direct && d.kind != RoomKind.GroupDirect) add(DetailsEntry.MENTIONS)
        add(DetailsEntry.FILES)
        if (threads) add(DetailsEntry.THREADS)
        if (d.discussions) add(DetailsEntry.DISCUSSIONS)
        if (d.teamChannels) add(DetailsEntry.CHANNELS)
        if (search) add(DetailsEntry.SEARCH)
        if (d.notifications != null) add(DetailsEntry.NOTIFICATIONS)
    }

    /** The screen an entry puts over the details, null for one of the room's own screens. */
    fun panel(entry: DetailsEntry): PanelKind? = when (entry) {
        DetailsEntry.MEMBERS -> PanelKind.MEMBERS
        DetailsEntry.PINNED -> PanelKind.PINNED
        DetailsEntry.STARRED -> PanelKind.STARRED
        DetailsEntry.MENTIONS -> PanelKind.MENTIONS
        DetailsEntry.FILES -> PanelKind.FILES
        DetailsEntry.NOTIFICATIONS -> PanelKind.NOTIFICATIONS
        DetailsEntry.DISCUSSIONS -> PanelKind.DISCUSSIONS
        DetailsEntry.CHANNELS -> PanelKind.CHANNELS
        DetailsEntry.CALL, DetailsEntry.THREADS, DetailsEntry.SEARCH -> null
    }

    /**
     * The actions offered now, by the facade's word only: the favourite's (as it stands), hide,
     * leave; with [admin] (the details screen, not the room list's sheet) also archive or
     * unarchive (`actions.archive`) and delete.
     */
    fun actions(d: RoomDetails, admin: Boolean = false): List<RoomAction> = buildList {
        if (d.actions.favorite) add(if (d.favorite) RoomAction.UNFAVORITE else RoomAction.FAVORITE)
        if (d.actions.hide) add(RoomAction.HIDE)
        if (d.actions.leave) add(RoomAction.LEAVE)
        if (!admin) return@buildList
        when (d.actions.archive) {
            ArchiveAction.ARCHIVE -> add(RoomAction.ARCHIVE)
            ArchiveAction.UNARCHIVE -> add(RoomAction.UNARCHIVE)
            ArchiveAction.NOT_OFFERED -> {}
        }
        if (d.actions.delete) add(RoomAction.DELETE)
    }

    /**
     * The encryption actions offered now, by the room header's flags only (the details screen,
     * as the desktop's room menu): "Disable encryption" or "Enable encryption" where `can_toggle`
     * (by `encrypted`), "Reset encryption keys" where `can_reset_key`; none before the header.
     */
    fun encryptionActions(e: RoomEncryption?): List<RoomAction> = buildList {
        if (e == null) return@buildList
        if (e.canToggle) add(if (e.encrypted) RoomAction.DISABLE_ENCRYPTION else RoomAction.ENABLE_ENCRYPTION)
        if (e.canResetKey) add(RoomAction.RESET_ROOM_KEY)
    }

    /** Whether [action] is one of the room's encryption actions. */
    fun encryption(action: RoomAction): Boolean =
        action == RoomAction.ENABLE_ENCRYPTION || action == RoomAction.DISABLE_ENCRYPTION || action == RoomAction.RESET_ROOM_KEY

    /**
     * The disable question's hint to reset the keys instead, where [e] offers the reset (the
     * desktop's dialog); null for any other question.
     */
    fun resetHint(action: RoomAction, e: RoomEncryption?): LocalizedText? =
        if (action == RoomAction.DISABLE_ENCRYPTION && e?.canResetKey == true) text("e2e.disable_room_reset_hint") else null

    /** Whether the room's settings form is offered ("Edit"). */
    fun edit(d: RoomDetails): Boolean = d.actions.edit

    /** Whether [action] asks first (a dialog with the room's name): all but the favourite's. */
    fun confirms(action: RoomAction): Boolean = action != RoomAction.FAVORITE && action != RoomAction.UNFAVORITE

    /**
     * The key of [action]'s row: one for an action and its opposite, which takes its place once it
     * is done, so that the row stays and keeps the keyboard's focus.
     */
    fun rowKey(action: RoomAction): RoomAction = when (action) {
        RoomAction.UNFAVORITE -> RoomAction.FAVORITE
        RoomAction.UNARCHIVE -> RoomAction.ARCHIVE
        RoomAction.DISABLE_ENCRYPTION -> RoomAction.ENABLE_ENCRYPTION
        else -> action
    }

    /** Whether [action] is drawn in the error colour (it ends something for the user or for everyone). */
    fun destructive(action: RoomAction): Boolean =
        action == RoomAction.LEAVE || action == RoomAction.DELETE || action == RoomAction.DISABLE_ENCRYPTION || action == RoomAction.RESET_ROOM_KEY

    /** The action's label (on the row, the sheet and the dialog's button). */
    fun label(action: RoomAction): LocalizedText = when (action) {
        RoomAction.FAVORITE -> text("room_panel.favorite")
        RoomAction.UNFAVORITE -> text("room_panel.unfavorite")
        RoomAction.HIDE -> text("room_panel.hide")
        RoomAction.LEAVE -> text("room_panel.leave")
        RoomAction.ARCHIVE -> text("mobile.details.archive")
        RoomAction.UNARCHIVE -> text("mobile.details.unarchive")
        RoomAction.DELETE -> text("room_panel.delete")
        RoomAction.ENABLE_ENCRYPTION -> text("e2e.enable_room")
        RoomAction.DISABLE_ENCRYPTION -> text("e2e.disable_room")
        RoomAction.RESET_ROOM_KEY -> text("e2e.reset_room_key")
    }

    /** The confirming button of [action]'s question: named for the action ("Delete", never "OK"). */
    fun button(action: RoomAction): LocalizedText = when (action) {
        RoomAction.DELETE -> text("admin.delete")
        RoomAction.ENABLE_ENCRYPTION -> text("e2e.enable_room_confirm")
        RoomAction.DISABLE_ENCRYPTION -> text("e2e.disable_room_confirm")
        RoomAction.RESET_ROOM_KEY -> text("e2e.reset_room_key_confirm")
        else -> label(action)
    }

    /** The title of [action]'s question, where it has one (the encryption actions', as the desktop's dialogs). */
    fun title(action: RoomAction): LocalizedText? = if (encryption(action)) label(action) else null

    /** The question before [action], with the room's [name] (the desktop's sentences). */
    fun question(action: RoomAction, name: String): LocalizedText? = when (action) {
        RoomAction.HIDE -> text("room_panel.confirm_hide", "room" to name)
        RoomAction.LEAVE -> text("room_panel.confirm_leave", "room" to name)
        RoomAction.ARCHIVE -> text("mobile.details.confirm_archive", "room" to name)
        RoomAction.UNARCHIVE -> text("mobile.details.confirm_unarchive", "room" to name)
        RoomAction.DELETE -> text("mobile.details.confirm_delete", "room" to name)
        RoomAction.ENABLE_ENCRYPTION -> text("e2e.enable_room_body")
        RoomAction.DISABLE_ENCRYPTION -> text("e2e.disable_room_body")
        RoomAction.RESET_ROOM_KEY -> text("e2e.reset_room_key_body")
        RoomAction.FAVORITE, RoomAction.UNFAVORITE -> null
    }

    /** What the room is: its kind's name. */
    fun kind(kind: RoomKind): LocalizedText = when (kind) {
        RoomKind.Channel -> text("room_panel.type_channel")
        RoomKind.Private -> text("room_panel.type_private")
        RoomKind.Direct, RoomKind.GroupDirect -> text("room_panel.type_direct")
        RoomKind.Discussion -> text("room_panel.type_discussion")
        is RoomKind.Team -> text("room_panel.type_team")
        RoomKind.Omnichannel -> text("sidebar.omnichannel")
    }

    /** The room's marks as chips: read-only, archived, encrypted, broadcast. */
    fun marks(d: RoomDetails): List<LocalizedText> = buildList {
        if (d.readOnly) add(text("room_panel.read_only"))
        if (d.archived) add(text("room_panel.archived"))
        if (d.encrypted) add(text("room_panel.encrypted"))
        if (d.broadcast) add(text("create_room.broadcast"))
    }

    /** The member count's line, when the server sent one. */
    fun members(d: RoomDetails): LocalizedText? = d.memberCount?.let { text("room_panel.members_count", "count" to it.toLong()) }

    /** The titles of the three message lists. */
    fun listTitle(kind: PanelKind): LocalizedText? = when (kind) {
        PanelKind.PINNED -> text("room_panel.pinned")
        PanelKind.STARRED -> text("room_panel.starred")
        PanelKind.MENTIONS -> text("room_panel.mentions")
        PanelKind.FILES -> text("room_panel.files")
        PanelKind.MEMBERS -> text("room_panel.members")
        PanelKind.DETAILS -> text("room_panel.room_info")
        PanelKind.ADD_PEOPLE -> text("room_panel.add_users")
        PanelKind.EDIT -> text("room_panel.room_settings")
        PanelKind.NOTIFICATIONS -> text("settings.notifications")
        PanelKind.DISCUSSIONS -> text("room_panel.discussions")
        PanelKind.CHANNELS -> text("room_panel.team_channels")
        PanelKind.START_DISCUSSION -> text("room_timeline.act_start_discussion")
    }

    /** The facade's list of a message list's screen, null for the other screens. */
    fun listKind(kind: PanelKind): MessageListKind? = when (kind) {
        PanelKind.PINNED -> MessageListKind.PINNED
        PanelKind.STARRED -> MessageListKind.STARRED
        PanelKind.MENTIONS -> MessageListKind.MENTIONS
        else -> null
    }

    /** A message list with nothing in it. */
    fun empty(kind: PanelKind): LocalizedText = when (kind) {
        PanelKind.PINNED -> text("room_panel.no_pinned")
        PanelKind.STARRED -> text("room_panel.no_starred")
        PanelKind.MENTIONS -> text("room_panel.no_mentions")
        PanelKind.FILES -> text("room_panel.no_files")
        else -> text("mobile.details.nothing")
    }

    /**
     * The sentence of an action that failed: a refusal its own; not connected: nothing was
     * changed; after a rate limit, the network, a time-out, the server's or an internal error, or
     * an exception that is not the facade's, the action may have happened (the room list tells);
     * the rest as the room's errors.
     */
    fun failure(e: Exception, action: RoomAction? = null): LocalizedText {
        if (e !is FfiException) return text("mobile.details.unknown_outcome")
        val info = ErrorText.info(e)
        return when (val kind = info.kind) {
            // The room key's reset while the keys are not loaded: the desktop's sentence of it.
            is ErrorKind.Refused -> if (action == RoomAction.RESET_ROOM_KEY && kind.refusal == Refusal.ENCRYPTION_NOT_WAITING) {
                text("e2e.reset_not_ready")
            } else {
                ErrorText.refusal(kind.refusal, null)
            }
            ErrorKind.NotConnected -> text("mobile.admin.not_connected")
            else -> if (unknownOutcome(e)) text("mobile.details.unknown_outcome") else ErrorText.room(info)
        }
    }

    /**
     * Whether the action may have happened all the same (docs/mobile.md: after a write, these all
     * mean "may have happened"; so does an exception that is not the facade's, a panic in the core).
     */
    fun unknownOutcome(e: Throwable): Boolean = when (e) {
        is FfiException.RateLimited, is FfiException.Network, is FfiException.Timeout, is FfiException.Server, is FfiException.Internal -> true
        is FfiException, is CancellationException -> false
        else -> e is Exception
    }

    private val ADDRESS = Regex("""(?i)(?:https?://|mailto:)\S+""")
    private const val TRAILING = ".,;:!?)]}'\"»”’>"

    /**
     * The addresses in a room's plain text (its topic, announcement, description) that a tap
     * opens: `http`, `https` and `mailto` up to the next white space, without the punctuation
     * that ends a sentence, and only those [LinkRules] opens.
     */
    fun links(text: String): List<Pair<IntRange, String>> = ADDRESS.findAll(text).mapNotNull { m ->
        val url = m.value.trimEnd { it in TRAILING }
        if (!LinkRules.opens(url)) null else (m.range.first until m.range.first + url.length) to url
    }.toList()

    /**
     * The host that [url], shown as it is, opens, when user info stands before it
     * (`https://a.example@b.example`): the reader sees the wrong one first. Null for any other.
     */
    fun hostBehindUser(url: String): String? {
        if (url.startsWith("mailto:", ignoreCase = true)) return null
        val authority = url.substringAfter(':').trimStart('/', '\\').takeWhile { it !in "/\\?#" }
        return authority.substringAfterLast('@', "").lowercase().takeIf { it.isNotEmpty() }
    }

    /** The sentence after an action the facade carried out (null: the screen shows it). */
    fun done(action: RoomAction): LocalizedText? = when (action) {
        RoomAction.HIDE -> text("room_panel.hidden_ok")
        RoomAction.LEAVE -> text("room_panel.left_ok")
        RoomAction.ARCHIVE -> text("preview.system.room-archived")
        RoomAction.UNARCHIVE -> text("preview.system.room-unarchived")
        RoomAction.DELETE -> text("room_panel.deleted_ok")
        RoomAction.ENABLE_ENCRYPTION -> text("e2e.enabled_for_room")
        RoomAction.DISABLE_ENCRYPTION -> text("e2e.disabled_for_room")
        RoomAction.RESET_ROOM_KEY -> text("e2e.room_key_reset")
        RoomAction.FAVORITE, RoomAction.UNFAVORITE -> null
    }
}

/**
 * The details of room [key] and its actions, for the details screen and the room list's sheet.
 * [read] (`Room.details`) is asked when the model starts and again whenever [digests] (the room
 * timeline's `RoomHeader.details_digest`) brings another value than the one last read: never for
 * the same digest twice, never by a timer. [run] carries out an action once per tap: busy until
 * the facade answers, a second tap meanwhile does nothing, nor does one on another screen of the
 * room ([gate]); nothing is shown as done before the facade's answer (the favourite's row follows
 * the details read after it). [act] calls the facade; [done] gets an action the facade carried
 * out (the screens of a hidden or left room close); [post] says a sentence. An action runs in
 * [actionScope] (the app's): it ends and does its follow-up also when this model has been closed
 * meanwhile. [failureInPlace]: a failure is the screen's own line ([DetailsState.failure]) while
 * the model is open, a notice once it is closed. [close] ends it.
 *
 * [notify] changes the room's notification settings, shown at once ([DetailsState.notifications])
 * and sent by [save] in their turn ([notifyGate]), in [actionScope] too: [save] asks its argument
 * what is left to send, sends it and reads the details after it. One that failed is taken back
 * with its sentence.
 */
class RoomDetailsModel(
    val key: OpenRoom,
    private val scope: CoroutineScope,
    digests: Flow<ULong?>,
    private val read: suspend () -> RoomDetails,
    private val act: suspend (RoomAction) -> Unit,
    private val post: (LocalizedText) -> Unit,
    private val done: (RoomAction) -> Unit,
    private val log: (String) -> Unit,
    private val actionScope: CoroutineScope = scope,
    private val gate: RoomActionGate = RoomActionGate(),
    private val failureInPlace: Boolean = false,
    private val notifyGate: NotifyGate = NotifyGate(),
    private val save: suspend (turn: suspend () -> RoomNotificationsChanges?) -> RoomDetails? = { null },
) : PanelModel {
    private val lock = Any()
    private val stateFlow = MutableStateFlow(DetailsState())
    private var readJob: Job? = null
    private var started = false
    private var lastDigest: ULong? = null
    private var reads = 0L
    private var closed = false

    val state: StateFlow<DetailsState> = stateFlow.asStateFlow()

    /** Where the details' list was (first item, offset); the screen sets it and reads it back (a rotation, the return from an entry). */
    @Volatile
    var position: Pair<Int, Int> = 0 to 0

    private val watcher = NotifyGate.Watcher(::settingsChanged)

    init {
        notifyGate.watch(key, watcher)
        scope.launch { gate.busy(key).collect { b -> stateFlow.update { it.copy(busy = b) } } }
        scope.launch {
            digests.collect { digest ->
                val again = synchronized(lock) {
                    val first = !started
                    started = true
                    val changed = digest != null && digest != lastDigest
                    if (digest != null) lastDigest = digest
                    first || changed
                }
                if (again) reload()
            }
        }
    }

    /** Reads the details again (Retry, after an action). */
    fun reload() = synchronized(lock) {
        val mine = ++reads
        readJob?.cancel()
        readJob = scope.launch {
            val answer = try {
                Result.success(read())
            } catch (e: CancellationException) {
                throw e
            } catch (e: FfiException) {
                Result.failure(e)
            }
            synchronized(lock) {
                if (mine != reads) return@launch
                answer.fold(
                    onSuccess = { d -> stateFlow.update { it.copy(details = d, error = null) } },
                    onFailure = { e ->
                        log("room details failed: ${e.javaClass.simpleName}")
                        stateFlow.update { it.copy(error = ErrorText.room(e as FfiException)) }
                    },
                )
            }
        }
    }

    /** Carries out [action] (confirmed already where it asks first); nothing while one of the room runs. */
    fun run(action: RoomAction) {
        if (!gate.begin(key, action)) return
        synchronized(lock) { stateFlow.update { it.copy(failure = null) } }
        actionScope.launch {
            val failed = try {
                act(action)
                null
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                // Also one that is not the facade's: it may have happened all the same.
                e
            } finally {
                // Every way out, also an exception that is not the facade's (a panic in the core).
                gate.end(key)
            }
            if (failed == null) {
                DetailsRules.done(action)?.let(post)
                // The marks and the actions follow the details read after it.
                if (action == RoomAction.FAVORITE || action == RoomAction.UNFAVORITE || action == RoomAction.ARCHIVE || action == RoomAction.UNARCHIVE || DetailsRules.encryption(action)) reload()
                done(action)
            } else {
                log("room action failed: ${failed.javaClass.simpleName}")
                say(DetailsRules.failure(failed, action))
                // The state tells what happened: the favourite's row follows it.
                reload()
            }
        }
    }

    /** Changes the room's notification settings; nothing where they are not offered. */
    fun notify(changes: RoomNotificationsChanges) {
        synchronized(lock) {
            if (closed || stateFlow.value.details?.notifications == null) return
            stateFlow.update { it.copy(failure = null) }
        }
        val ticket = notifyGate.begin(key, changes)
        actionScope.launch {
            var fresh: RoomDetails? = null
            val failed = try {
                fresh = save(ticket::turn)
                null
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                e
            } finally {
                // Every way out: what is shown is what the room holds.
                ticket.end(fresh)
            }
            if (failed != null) {
                log("room notifications failed: ${failed.javaClass.simpleName}")
                say(NotifyRules.failure(failed))
                reload()
            }
        }
    }

    /** [NotifyGate.Watcher]: another screen's changes of this room too. */
    private fun settingsChanged(pending: RoomNotificationsChanges, fresh: RoomDetails?) {
        synchronized(lock) {
            if (closed) return
            stateFlow.update { if (fresh == null) it.copy(pending = pending) else it.copy(pending = pending, details = fresh, error = null) }
            // A change made elsewhere since [fresh] was read is not lost.
            if (fresh != null) reload()
        }
    }

    /** A failure's sentence: the screen's own line while it is open and shows them, else a notice. */
    private fun say(sentence: LocalizedText) {
        val shown = failureInPlace && synchronized(lock) {
            if (!closed) stateFlow.update { it.copy(failure = sentence) }
            !closed
        }
        if (!shown) post(sentence)
    }

    override fun close() {
        // Before [lock]: the gate calls the model under its own.
        notifyGate.unwatch(key, watcher)
        synchronized(lock) {
            closed = true
            reads++
            scope.cancel()
        }
    }
}
