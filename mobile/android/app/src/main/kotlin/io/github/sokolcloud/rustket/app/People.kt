package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.Author
import io.github.sokolcloud.rustket.ffi.BlockAction
import io.github.sokolcloud.rustket.ffi.BlockOutcome
import io.github.sokolcloud.rustket.ffi.DirectoryRow
import io.github.sokolcloud.rustket.ffi.DirectoryRowKind
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.MemberAction
import io.github.sokolcloud.rustket.ffi.MemberRow
import io.github.sokolcloud.rustket.ffi.MembersPage
import io.github.sokolcloud.rustket.ffi.MembersQuery
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.UserCard
import io.github.sokolcloud.rustket.ffi.UserRef
import java.time.format.DateTimeFormatter
import java.util.Locale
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

/** A room's members' list ([Pager] of [MemberRow]; its filter is "online only", a [Boolean]). */
typealias MembersModel = Pager<MemberRow>

/**
 * The members of room [key] (`Room.members`): all of them at once when the screen comes to the
 * front ([front]; [Pager.toFront] later), then by "online only" ([Pager.filter], at once) and the
 * text typed (after [pauseMs]); paged by `next_offset` once per reach. A snapshot of the moment:
 * nothing is asked again by itself.
 */
fun Members(
    key: OpenRoom,
    scope: CoroutineScope,
    pauseMs: Long,
    load: suspend (MembersQuery) -> MembersPage,
    log: (String) -> Unit,
    front: Boolean = true,
): MembersModel = Pager(
    key,
    scope,
    pauseMs,
    { text, filter, offset -> load(MembersQuery(text, filter == true, offset)).let { PageOf(it.rows, it.nextOffset, it.total) } },
    { it.userId },
    log,
    front = front,
    fixed = true,
    failure = MembersRules::failure,
    filter = false,
)

object MembersRules {
    /** As a search's, but a room whose members the user may not see says so in its own words. */
    fun failure(e: FfiException): SearchFailure {
        val kind = ErrorText.info(e).kind
        if (kind is ErrorKind.Refused && kind.refusal == Refusal.NOT_ALLOWED) return SearchFailure(text("mobile.members.not_allowed"), retry = false)
        return MessageSearchRules.failure(e)
    }

    /** The screen's title: "Members (128)" once the server counted them, else "Members". */
    fun title(total: ULong?): LocalizedText =
        total?.let { text("mobile.members.title", "count" to it.toLong().coerceAtLeast(0)) } ?: text("room_panel.members")

    /** Whether "online only" is on in [s] (its filter). */
    fun onlineOnly(s: PagedState<*>): Boolean = s.filter == true

    /** What the list shows when the first page is empty: none found, or none online. */
    fun nothing(s: PagedState<*>): LocalizedText =
        if (onlineOnly(s) || s.asked.isNotEmpty()) text("room_panel.no_members") else text("mobile.details.nothing")
}

/** A role's chip: its id and the app's label, null for a role it has no label of (a custom role: its id is shown). */
data class RoleChip(val id: String, val label: LocalizedText?)

object RoleRules {
    fun label(id: String): LocalizedText? = when (id) {
        "owner" -> text("room_panel.role_owner")
        "moderator" -> text("room_panel.role_moderator")
        "leader" -> text("room_panel.role_leader")
        "admin" -> text("room_panel.role_admin")
        "bot" -> text("room_panel.role_bot")
        "user" -> text("room_panel.role_user")
        else -> null
    }

    /** Chips of [first] then [then], each role once, blank ids left out. */
    fun chips(first: List<String>, then: List<String> = emptyList()): List<RoleChip> =
        (first + then).filter { it.isNotBlank() }.distinct().map { RoleChip(it, label(it)) }
}

/** What "Message" on a card does: nothing, the direct room the user has, or a direct room asked by user name. */
sealed interface CardAction {
    data class Room(val rid: String) : CardAction

    data class User(val username: String) : CardAction
}

/** Why a card could not be read: its sentence, and whether Retry is offered. */
data class CardFailure(val text: LocalizedText, val retry: Boolean)

object CardRules {
    private const val DAY_MIN = 24 * 60
    private const val MINUTE_MS = 60_000L

    /** The card of a member of a room's list: by id (the row's user name is a display text). */
    fun ofMember(row: MemberRow): UserRef = UserRef.Id(row.userId)

    /** The card of a message's author: by id (the author's user name is cut for showing); none without an id. */
    fun ofAuthor(author: Author): UserRef? = author.userId.takeIf { it.isNotEmpty() }?.let { UserRef.Id(it) }

    /** The card of a person's row of the directory, by id; none for a room. */
    fun ofDirectory(row: DirectoryRow): UserRef? =
        if (row.kind == DirectoryRowKind.User && row.id.isNotEmpty()) UserRef.Id(row.id) else null

    /** The card of a person found by the room list's search (a long press), by id; none without one. */
    fun ofFound(line: FoundLine.Person): UserRef? = line.userId.takeIf { it.isNotEmpty() }?.let { UserRef.Id(it) }

    /** The card a tap on a mention opens: a `@user` mention's, by user name; null for a room's (it opens the room). */
    fun ofMention(target: AppTarget): UserRef? = (target as? AppTarget.User)?.username?.takeIf { it.isNotEmpty() }?.let { UserRef.Username(it) }

    /** The card of a one-to-one direct message's partner (`RoomDetails.dm_username`), by user name. */
    fun ofPartner(username: String): UserRef = UserRef.Username(username)

    /** "Message": none on one's own card or where the facade says the user cannot write; the room the user has, else by user name. */
    fun action(card: UserCard): CardAction? = when {
        card.isMe || !card.canMessage -> null
        !card.directRid.isNullOrEmpty() -> CardAction.Room(card.directRid!!)
        card.username.isNotEmpty() -> CardAction.User(card.username)
        else -> null
    }

    /** The roles' chips: the room's first (when the card was opened from a room), then the server's. */
    fun roles(card: UserCard): List<RoleChip> = RoleRules.chips(card.roomRoles.orEmpty(), card.roles)

    /** The minute of the day (0 until 1440) at [nowMs] (UTC milliseconds) for a person [offsetMin] minutes off UTC. */
    fun minuteOfDay(nowMs: Long, offsetMin: Int): Int =
        Math.floorMod(Math.floorDiv(nowMs, MINUTE_MS) + offsetMin, DAY_MIN.toLong()).toInt()

    /** [minute] of the day as a clock: "14:05", or "2:05 PM" (in [locale]'s words) when the device does not use 24 hours. */
    fun clock(minute: Int, h24: Boolean, locale: Locale = Locale.ROOT): String {
        val h = minute / 60
        val m = minute % 60
        if (h24) return String.format(Locale.ROOT, "%02d:%02d", h, m)
        return java.time.LocalTime.of(h, m).format(DateTimeFormatter.ofPattern("h:mm a", locale))
    }

    /** The person's local time at [nowMs], null without an offset. */
    fun localTime(nowMs: Long, offsetMin: Int?, h24: Boolean = true, locale: Locale = Locale.ROOT): String? =
        offsetMin?.let { clock(minuteOfDay(nowMs, it), h24, locale) }

    /** How long until the next minute starts after [nowMs] (1 to 60,000 ms): the card's clock moves then. */
    fun untilNextMinute(nowMs: Long): Long = MINUTE_MS - Math.floorMod(nowMs, MINUTE_MS)

    fun failure(e: FfiException): CardFailure {
        val info = ErrorText.info(e)
        return when (val kind = info.kind) {
            is ErrorKind.Refused -> when (kind.refusal) {
                Refusal.UNKNOWN_USER -> CardFailure(text("mobile.card.unknown_user"), retry = false)
                else -> CardFailure(ErrorText.room(info), retry = kind.refusal != Refusal.NOT_ALLOWED)
            }
            // A user name or id the facade does not take: no such user.
            ErrorKind.InvalidArgument -> CardFailure(text("mobile.card.unknown_user"), retry = false)
            is ErrorKind.RateLimited -> CardFailure(ErrorText.rateLimited(kind.retryAfterMs), retry = true)
            else -> CardFailure(ErrorText.room(info), retry = true)
        }
    }
}

/**
 * What a user's card shows: the [card] read, [loading] while it is asked, [failure] when it could
 * not be (Retry takes a tap once [canRetry]: after a rate limit's wait). A member's action:
 * [busy] while it runs (one at a time), [said] the sentence of how the last one ended,
 * [actionsGone] once the member was removed or found not in the room, or the room is gone (their
 * actions leave the card).
 */
data class CardState(
    val card: UserCard? = null,
    val loading: Boolean = true,
    val failure: CardFailure? = null,
    val canRetry: Boolean = true,
    val busy: MemberAction? = null,
    val said: CardLine? = null,
    val actionsGone: Boolean = false,
) {
    // Names, the bio and the status text are never written out.
    override fun toString(): String =
        "CardState(card=${card != null}, loading=$loading, failure=${failure != null}, canRetry=$canRetry, busy=$busy, said=${said != null}, actionsGone=$actionsGone)"
}

/**
 * A user's card ([who], with room [rid] when opened from a room: `Account.user_card`), read once
 * when it opens; Retry after a failure. A snapshot of the moment: nothing is asked again by
 * itself. [over]: the navigation it was opened over (a sheet closes when that changes); null for
 * the partner's card on a direct message's details. [close] cancels the call.
 *
 * A member's action ([act], on a card opened from room [rid]: `Room.member_action` on that room's
 * handle) runs once per tap, in [actionScope] (the app's): closing the card does not stop it.
 * Its end is said in the card ([CardState.said]) and the card is read again
 * ([MemberRules.outcome]); once the card is closed, a failure or an outcome not known is said by
 * [post] (the room's screen) and success says nothing more. Done or not known, the room's members
 * list is read again ([membersChanged], also once the card is closed). Never repeated by the app.
 *
 * Blocking: where the card's room is the direct message with the person (`UserCard.block`) it is a
 * member's action of that room; on any other card, also one opened from no room (the directory, a
 * search), it is the account's ([blockPerson]: `Account.block_person`, offered by
 * `UserCard.blocking`), which also ignores them in the card's room. Where a call failed and the
 * card read again shows the change all the same, it says so instead ([MemberOutcome.shown]).
 */
class UserCardModel(
    val serverId: String,
    val who: UserRef,
    val rid: String?,
    private val scope: CoroutineScope,
    private val load: suspend (UserRef, String?) -> UserCard,
    private val log: (String) -> Unit,
    internal val over: NavState? = null,
    private val act: (suspend (MemberAction, String, String) -> Unit)? = null,
    private val actionScope: CoroutineScope = scope,
    private val post: (LocalizedText) -> Unit = {},
    private val membersChanged: () -> Unit = {},
    /** Whether the card offers the member's actions of `member`; false: only blocking (a direct message's details). */
    private val members: Boolean = true,
    /** Blocks (true) or unblocks the person of this id and user name (and the card's room, if any); null: only in their direct message. */
    private val blockPerson: (suspend (String, String, Boolean) -> BlockOutcome)? = null,
) : PanelModel {
    private val lock = Any()
    private var asks = 0L
    private var closed = false
    private var job: Job? = null
    private val stateFlow = MutableStateFlow(CardState())

    val state: StateFlow<CardState> = stateFlow.asStateFlow()

    init {
        synchronized(lock) { ask() }
    }

    /** Asks again after a failure that offers Retry (once its wait is over). */
    fun retry() = synchronized(lock) {
        val s = stateFlow.value
        val f = s.failure ?: return
        if (!f.retry || !s.canRetry || s.loading) return
        ask()
    }

    /** Whether the card's actions take a tap: none runs and the card is not being read (again). */
    fun takesATap(s: CardState = stateFlow.value): Boolean = s.busy == null && !s.loading

    /**
     * The member actions the card offers now: what `member` offers (none once they left the
     * room, nor without a room's handle), then Block or Unblock where `block` (the direct room it
     * was opened from, on its handle) or, on any other card, `blocking` offers it.
     */
    fun actions(s: CardState = stateFlow.value): List<MemberAction> {
        val card = s.card ?: return emptyList()
        val member = if (act != null && members && !s.actionsGone) MemberRules.offered(card.member) else emptyList()
        val block = when {
            fromARoom(card) -> card.blocking.action
            act == null || s.actionsGone -> BlockAction.NOT_OFFERED
            else -> card.block
        }
        return member + listOfNotNull(MemberRules.blockOffered(block))
    }

    /** Whether Block and Unblock on [card] are the account's ([blockPerson]), not the direct room's own. */
    private fun fromARoom(card: UserCard): Boolean = blockPerson != null && card.block == BlockAction.NOT_OFFERED

    /** The question before [action] on [user] of [card] in the room named [room]; null for one that does not ask. */
    fun question(action: MemberAction, card: UserCard, user: String, room: String): LocalizedText? =
        if (action == MemberAction.BLOCK && fromARoom(card)) MemberRules.blockQuestion(user, card.blocking.ignores) else MemberRules.question(action, user, room)

    /** Whether the card offers "Report user" (`can_report`): with or without a room. */
    fun canReport(s: CardState = stateFlow.value): Boolean = s.card?.canReport == true

    /**
     * Carries out [action] on the card's person (confirmed already where it asks first): nothing
     * while another runs or the card is read again after it ([takesATap]: the card on screen is
     * the one before the action), after the card closed, or when the card does not offer it.
     */
    fun run(action: MemberAction) {
        val card = synchronized(lock) {
            val s = stateFlow.value
            val c = s.card
            if (closed || c == null || !takesATap(s) || action !in actions(s)) return
            stateFlow.value = s.copy(busy = action, said = null)
            c
        }
        val name = card.name.ifEmpty { card.username }
        val block = blockPerson.takeIf { fromARoom(card) && (action == MemberAction.BLOCK || action == MemberAction.UNBLOCK) }
        actionScope.launch {
            var blocked: BlockOutcome? = null
            val error = try {
                if (block != null) blocked = block(card.userId, card.username, action == MemberAction.BLOCK) else act!!(action, card.userId, card.username)
                null
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                e
            }
            // Only the kinds: never who.
            if (error != null) log("member action $action failed: ${error.javaClass.simpleName}")
            blocked?.failed?.let { log("member action $action ended halfway: ${it.kind.javaClass.simpleName}") }
            val outcome = if (block != null) MemberRules.blockOutcome(action, name, blocked, error) else MemberRules.outcome(action, name, error)
            if (outcome.membersChanged) membersChanged()
            val shown = synchronized(lock) {
                if (closed) return@synchronized false
                stateFlow.update {
                    it.copy(busy = null, said = CardLine(outcome.line, outcome.failed), actionsGone = it.actionsGone || outcome.actionsGone)
                }
                if (outcome.readAgain) ask(outcome.shown?.let { Shown(action, it) })
                true
            }
            if (!shown && (outcome.failed || outcome.tell)) post(outcome.line)
        }
    }

    private fun opposite(action: MemberAction) = if (action == MemberAction.BLOCK) MemberAction.UNBLOCK else MemberAction.BLOCK

    override fun close() = synchronized(lock) {
        closed = true
        asks++
        scope.cancel()
    }

    /** What the card says instead of the failure of [action] once it no longer offers [action] but its opposite. */
    private class Shown(val action: MemberAction, val line: LocalizedText)

    /** Under [lock]. [after]: the block or unblock this read follows, whose call failed. */
    private fun ask(after: Shown? = null) {
        val mine = ++asks
        job?.cancel()
        stateFlow.update { it.copy(loading = true, failure = null) }
        job = scope.launch {
            val answer = try {
                Result.success(load(who, rid))
            } catch (e: CancellationException) {
                throw e
            } catch (e: FfiException) {
                Result.failure(e)
            }
            synchronized(lock) {
                if (mine != asks) return@launch
                answer.fold(
                    onSuccess = { c ->
                        stateFlow.update {
                            val next = it.copy(card = c, loading = false, failure = null, canRetry = true)
                            if (after != null && opposite(after.action) in actions(next)) next.copy(said = CardLine(after.line, error = false)) else next
                        }
                    },
                    onFailure = { e ->
                        // Only the class: never who.
                        log("user card failed: ${e.javaClass.simpleName}")
                        val wait = (ErrorText.info(e as FfiException).kind as? ErrorKind.RateLimited)?.retryAfterMs
                        stateFlow.update { it.copy(card = null, loading = false, failure = CardRules.failure(e), canRetry = wait == null) }
                        if (wait != null) {
                            scope.launch {
                                delay(wait.toSafeLong())
                                synchronized(lock) { if (mine == asks) stateFlow.update { it.copy(canRetry = true) } }
                            }
                        }
                    },
                )
            }
        }
    }

    // Who it is (a user name) is never written out.
    override fun toString(): String = "UserCardModel($serverId, ${if (who is UserRef.Id) "by id" else "by name"}, room=${rid != null})"
}
