package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.RoomFlows
import io.github.sokolcloud.rustket.ffi.Account
import io.github.sokolcloud.rustket.ffi.CutUpload
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.FindResults
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.MentionKind
import io.github.sokolcloud.rustket.ffi.MentionRef
import io.github.sokolcloud.rustket.ffi.NameCheck
import io.github.sokolcloud.rustket.ffi.NewRoom
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.RoomObserver
import io.github.sokolcloud.rustket.ffi.RoomTarget
import io.github.sokolcloud.rustket.ffi.TargetRooms
import io.github.sokolcloud.rustket.ffi.Unsent
import io.github.sokolcloud.rustket.ffi.UserCard
import io.github.sokolcloud.rustket.ffi.UserRef
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

/**
 * What a search row, a directory row, a mention or a link names, to open through
 * `Account.open_target` (the facade decides what it is and whether it may be opened).
 */
sealed interface AppTarget {
    data class Room(val rid: String) : AppTarget

    data class Name(val name: String) : AppTarget

    data class User(val username: String) : AppTarget

    data class Users(val usernames: List<String>) : AppTarget

    fun ffi(): RoomTarget = when (this) {
        is Room -> RoomTarget.Room(rid)
        is Name -> RoomTarget.Name(name)
        is User -> RoomTarget.User(username)
        is Users -> RoomTarget.Users(usernames)
    }
}

/**
 * A room screen that starts from [target] of account [serverId]: "Opening…" with [title] (what
 * the row or the mention showed) until the facade answers with the room. [id] tells two opens
 * of one target apart; [again]: the user tapped Retry. Never in the saved state: after a process death the room list shows.
 */
data class OpenTarget(
    val serverId: String,
    val target: AppTarget,
    val title: String,
    val id: Long,
    val again: Boolean = false,
    /** The page this room was picked on ([OpenPick]): it opens only when a message may still go there, and its composer takes the message. */
    val pick: OpenPick? = null,
    /** What was on screen under the page of a share that was picked for another workspace: Back from here brings it back under the page. */
    val under: NavState? = null,
)

/** Where the open of an [OpenTarget] is. */
sealed interface TargetState {
    data object Opening : TargetState

    /** The facade opened room [rid]; the room screen takes the handle over ([TargetSession.take]). */
    data class Opened(val rid: String) : TargetState

    /**
     * It could not be opened: the sentence, with Back; with Retry beside it when a second try
     * may pass ([retry]), which takes a tap once [canRetry] (after a rate limit's wait).
     */
    data class Failed(val why: LocalizedText, val retry: Boolean = false, val canRetry: Boolean = false) : TargetState
}

/** A handle opened before its room session, with the observer it was opened with. */
class OpenedHandle(val flows: RoomFlows, val handle: RoomHandle)

/**
 * The open of one [OpenTarget]: `open_target` once ([open], given a fresh [RoomFlows]), its
 * room id learned from the handle. The handle waits here until the room's session takes it
 * ([take]); a handle nobody took is detached when this ends ([close]), also one that arrives
 * after the screen was left. Leaving while the call runs cancels it (the facade then keeps no
 * preview; a direct room it made stays the user's).
 */
class TargetSession(
    val opening: OpenTarget,
    private val scope: CoroutineScope,
    private val open: suspend (AppTarget, RoomObserver) -> RoomHandle,
    private val log: (String) -> Unit,
) {
    private val lock = Any()
    private var closed = false
    private var held: OpenedHandle? = null
    private var job: Job? = null
    private val stateFlow = MutableStateFlow<TargetState>(TargetState.Opening)

    val state: StateFlow<TargetState> = stateFlow.asStateFlow()

    fun start() {
        job = scope.launch {
            val flows = RoomFlows()
            val h = try {
                open(opening.target, flows)
            } catch (e: CancellationException) {
                throw e
            } catch (e: FfiException) {
                log("target open failed: ${e.javaClass.simpleName}")
                val kind = ErrorText.info(e).kind
                val retry = TargetText.retryable(kind)
                val wait = (kind as? ErrorKind.RateLimited)?.retryAfterMs
                stateFlow.value = TargetState.Failed(TargetText.failure(e, opening.target), retry, canRetry = retry && wait == null)
                if (retry && wait != null) {
                    delay(wait.toSafeLong())
                    stateFlow.update { s -> if (s is TargetState.Failed) s.copy(canRetry = true) else s }
                }
                return@launch
            }
            val rid = try {
                h.rid()
            } catch (e: Exception) {
                log("target open: no room id (${e.javaClass.simpleName})")
                h.detach()
                stateFlow.value = TargetState.Failed(text("directory.open_failed"))
                return@launch
            }
            val keep = synchronized(lock) {
                if (closed) false else true.also { held = OpenedHandle(flows, h) }
            }
            if (keep) stateFlow.value = TargetState.Opened(rid) else h.detach()
        }
    }

    /** The handle of room [rid], once; null when it is not that room's or already taken. */
    fun take(rid: String): OpenedHandle? = synchronized(lock) {
        val s = stateFlow.value
        if (closed || s !is TargetState.Opened || s.rid != rid) return null
        held.also { held = null }
    }

    /** Ends the open: a call still running is cancelled, a handle nobody took is detached. */
    fun close() {
        val h = synchronized(lock) {
            if (closed) return
            closed = true
            held.also { held = null }
        }
        // The call still running and everything waiting on this open end with it.
        scope.cancel()
        h?.handle?.detach()
    }
}

/** The sentences of a target that could not be opened. */
object TargetText {
    /** Whether a second try may pass: the network, a timeout, no connection yet, a rate limit (after its wait). */
    fun retryable(kind: ErrorKind): Boolean =
        kind == ErrorKind.Network || kind == ErrorKind.Timeout || kind == ErrorKind.NotConnected || kind is ErrorKind.RateLimited

    /** [target]: what was opened (a group direct message with more people than the server allows says so). */
    fun failure(e: FfiException, target: AppTarget? = null): LocalizedText {
        val info = ErrorText.info(e)
        return when (val kind = info.kind) {
            ErrorKind.UnknownRoom -> text("mobile.find.unknown_room")
            is ErrorKind.Refused -> when (kind.refusal) {
                // A user name nobody has (`open_target` with a user or users); a room that
                // cannot be opened otherwise.
                Refusal.OTHER ->
                    if (target is AppTarget.User || target is AppTarget.Users) text("mobile.find.unknown_user") else text("directory.open_failed")
                else -> ErrorText.refusal(kind.refusal, null)
            }
            ErrorKind.InvalidArgument ->
                if (target is AppTarget.Users) text("mobile.new.too_many") else text("directory.open_failed")
            else -> ErrorText.room(info)
        }
    }
}

/**
 * What a tap on a mention opens: `@user` the person, `#room` the room by name (its sign says that it
 * may be the room's display name, which a link never means); `@all`, `@here`
 * and the signed-in user's own name ([me]) nothing.
 */
object MentionRules {
    fun target(mention: MentionRef, me: String? = null): AppTarget? = when (mention.kind) {
        MentionKind.USER -> if (NewRules.isMe(mention.target, me)) null else AppTarget.User(mention.target)
        MentionKind.ROOM -> AppTarget.Name("#" + mention.target)
        MentionKind.ALL, MentionKind.HERE -> null
    }
}

/**
 * The facade's calls through which [AppCore] opens and makes rooms from what was found (tests
 * answer them with fakes); [FFI] is the account's.
 */
interface StartCalls {
    suspend fun openTarget(account: Account, target: AppTarget, observer: RoomObserver): RoomHandle

    /** [openTarget] of a room picked to put a message in: only when [rooms] allows it as it is now (`Account.open_target_for`). */
    suspend fun openTargetFor(account: Account, target: AppTarget, rooms: TargetRooms, observer: RoomObserver): RoomHandle =
        FfiRoomHandle(account.openTargetFor(target.ffi(), rooms, observer))

    /** The rooms and people a message can go to (`Account.forward_targets`). */
    suspend fun forwardTargets(account: Account, text: String, rooms: TargetRooms): FindResults = account.forwardTargets(text, rooms)

    suspend fun createRoom(account: Account, room: NewRoom): String

    suspend fun checkRoomName(account: Account, name: String): NameCheck

    /** Opens a handle of room [rid] of the account's list (`Account.open_room`), for the room list's sheet. */
    suspend fun openRoom(account: Account, rid: String, observer: RoomObserver): RoomHandle = FfiRoomHandle(account.openRoom(rid, observer))

    /** Opens a handle of thread [tmid] of room [rid] (`Account.open_thread`), for the thread's screen. */
    suspend fun openThread(account: Account, rid: String, tmid: String, observer: RoomObserver): RoomHandle =
        FfiRoomHandle(account.openThread(rid, tmid, observer))

    /** A user's card (`Account.user_card`). */
    suspend fun userCard(account: Account, who: UserRef, rid: String?): UserCard = account.userCard(who, rid)

    /** The files that the end of an earlier process cut off, once (`Account.take_cut_uploads`). */
    suspend fun takeCutUploads(account: Account): List<CutUpload> = account.takeCutUploads()

    /** What a sign-out would delete now (`Account.unsent`). */
    suspend fun unsent(account: Account): Unsent = account.unsent()

    companion object {
        val FFI: StartCalls = object : StartCalls {
            override suspend fun openTarget(account: Account, target: AppTarget, observer: RoomObserver): RoomHandle =
                FfiRoomHandle(account.openTarget(target.ffi(), observer))

            override suspend fun createRoom(account: Account, room: NewRoom): String = account.createRoom(room)

            override suspend fun checkRoomName(account: Account, name: String): NameCheck = account.checkRoomName(name)
        }
    }
}
