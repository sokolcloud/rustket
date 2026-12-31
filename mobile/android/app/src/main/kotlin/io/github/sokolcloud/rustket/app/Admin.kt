package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.BlockAction
import io.github.sokolcloud.rustket.ffi.BlockIgnore
import io.github.sokolcloud.rustket.ffi.BlockOutcome
import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.FindResults
import io.github.sokolcloud.rustket.ffi.IgnoreAction
import io.github.sokolcloud.rustket.ffi.InviteLink
import io.github.sokolcloud.rustket.ffi.InviteOutcome
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.MemberAction
import io.github.sokolcloud.rustket.ffi.MemberActions
import io.github.sokolcloud.rustket.ffi.MuteAction
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.RoleAction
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
 * What a member action ended with, as the card says it: [line] its sentence, [failed] anything but
 * done (said by the room's screen when the card is gone), [readAgain] the card is read again (it
 * shows what the room holds now), [actionsGone] the member's actions leave the card (they are no
 * longer in the room, or the room is gone), [membersChanged] the room's members list is read
 * again (done, or not known), [shown] what the card says instead once it is read again and shows
 * a failed block or unblock as done, [tell] the room's screen says [line] too when the card is gone
 * although nothing failed.
 */
data class MemberOutcome(
    val line: LocalizedText,
    val failed: Boolean,
    val readAgain: Boolean,
    val actionsGone: Boolean = false,
    val membersChanged: Boolean = false,
    val shown: LocalizedText? = null,
    val tell: Boolean = false,
)

/** A member's actions on their card (`UserCard.member`, `Room.member_action`): docs/mobile.md, "Managing a room's people". */
object MemberRules {
    /** The actions [m] offers, in the card's order: the three roles, mute (both for `Either`), remove, ignore. Nothing for null. */
    fun offered(m: MemberActions?): List<MemberAction> {
        if (m == null) return emptyList()
        return buildList {
            role(m.owner, MemberAction.SET_OWNER, MemberAction.REMOVE_OWNER)?.let(::add)
            role(m.moderator, MemberAction.SET_MODERATOR, MemberAction.REMOVE_MODERATOR)?.let(::add)
            role(m.leader, MemberAction.SET_LEADER, MemberAction.REMOVE_LEADER)?.let(::add)
            when (m.mute) {
                MuteAction.MUTE -> add(MemberAction.MUTE)
                MuteAction.UNMUTE -> add(MemberAction.UNMUTE)
                MuteAction.EITHER -> {
                    add(MemberAction.MUTE)
                    add(MemberAction.UNMUTE)
                }
                MuteAction.NOT_OFFERED -> Unit
            }
            if (m.remove) add(MemberAction.REMOVE)
            when (m.ignore) {
                IgnoreAction.IGNORE -> add(MemberAction.IGNORE)
                IgnoreAction.UNIGNORE -> add(MemberAction.UNIGNORE)
                IgnoreAction.NOT_OFFERED -> Unit
            }
        }
    }

    private fun role(r: RoleAction, set: MemberAction, remove: MemberAction): MemberAction? = when (r) {
        RoleAction.SET -> set
        RoleAction.REMOVE -> remove
        RoleAction.NOT_OFFERED -> null
    }

    /**
     * The card's block action for its offer [block] (`UserCard.block`: the partner of a one-to-one
     * direct room the card was opened from), after the member's actions as on the desktop.
     */
    fun blockOffered(block: BlockAction): MemberAction? = when (block) {
        BlockAction.BLOCK -> MemberAction.BLOCK
        BlockAction.UNBLOCK -> MemberAction.UNBLOCK
        BlockAction.NOT_OFFERED -> null
    }

    /**
     * The question before blocking [user] from their card in a room (`Account.block_person`): what
     * it does to direct messages and, where it also ignores them there ([ignores]:
     * `Blocking.ignores`), to their messages in the room.
     */
    fun blockQuestion(user: String, ignores: Boolean): LocalizedText =
        if (ignores) text("mobile.block.confirm_here", "user" to user) else text("mobile.block.confirm", "user" to user)

    /**
     * What a block (or unblock: [action]) of [user] from their card in a room ended with: [done]
     * the call's outcome, or its [error]. The card is read again after every end that may have
     * changed something: it then offers what is left to do. The room stays theirs and the user's
     * whatever became of the direct message. Whether what failed may have been done is
     * [WriteRules.mayHaveHappened]'s word: of the block alone in the call's outcome, of the whole
     * call in its [error].
     */
    fun blockOutcome(action: MemberAction, user: String, done: BlockOutcome?, error: Throwable?): MemberOutcome {
        val half = done?.failed
        return when {
            half != null && WriteRules.mayHaveHappened(half) ->
                MemberOutcome(text("mobile.block.half_unknown", "user" to user), failed = true, readAgain = true, shown = text("mobile.block.done_here", "user" to user))
            half != null ->
                MemberOutcome(text("mobile.block.half", "user" to user, "why" to ErrorText.room(half)), failed = true, readAgain = true, shown = text("mobile.block.done_here", "user" to user))
            done != null -> {
                val line = when (done.ignore) {
                    BlockIgnore.IGNORED -> text("mobile.block.done_here", "user" to user)
                    BlockIgnore.REFUSED -> text("mobile.block.done_not_here", "user" to user)
                    BlockIgnore.NOT_ASKED -> done(action, user)
                }
                MemberOutcome(line, failed = false, readAgain = true, tell = done.ignore == BlockIgnore.REFUSED)
            }
            error == null || WriteRules.mayHaveHappened(error) ->
                MemberOutcome(text("mobile.block.unknown", "user" to user), failed = true, readAgain = true, shown = done(action, user))
            // The direct message is gone, not the room of the card.
            error is FfiException.UnknownRoom -> MemberOutcome(text("mobile.member.may_have_happened"), failed = true, readAgain = true)
            // The block was not carried out, but a direct message made for it may stay.
            action == MemberAction.BLOCK && error is FfiException.NotConnected ->
                MemberOutcome(text("mobile.invite.not_connected"), failed = true, readAgain = false)
            else -> outcome(action, user, error).copy(actionsGone = false, membersChanged = false)
        }
    }

    /**
     * Whether [action] asks first: as the desktop muting and removing a member and blocking (not
     * unblocking), and here also making an owner, which stands first in the card, right under a thumb.
     */
    fun confirms(action: MemberAction): Boolean =
        action == MemberAction.SET_OWNER || action == MemberAction.MUTE || action == MemberAction.REMOVE || action == MemberAction.BLOCK

    /** Whether [action] is drawn in the error colour: removing a member, blocking. */
    fun destructive(action: MemberAction): Boolean = action == MemberAction.REMOVE || action == MemberAction.BLOCK

    /** The action's label (the desktop's user panel); removing from a team's main room removes from the team ([team]). */
    fun label(action: MemberAction, team: Boolean = false): LocalizedText = when (action) {
        MemberAction.SET_OWNER -> text("room_panel.set_owner")
        MemberAction.REMOVE_OWNER -> text("room_panel.unset_owner")
        MemberAction.SET_MODERATOR -> text("room_panel.set_moderator")
        MemberAction.REMOVE_MODERATOR -> text("room_panel.unset_moderator")
        MemberAction.SET_LEADER -> text("room_panel.set_leader")
        MemberAction.REMOVE_LEADER -> text("room_panel.unset_leader")
        MemberAction.MUTE -> text("room_panel.mute_user")
        MemberAction.UNMUTE -> text("room_panel.unmute_user")
        MemberAction.REMOVE -> if (team) text("room_panel.remove_from_team") else text("room_panel.remove_from_room")
        MemberAction.IGNORE -> text("room_panel.ignore")
        MemberAction.UNIGNORE -> text("room_panel.unignore")
        MemberAction.BLOCK -> text("moderation.block")
        MemberAction.UNBLOCK -> text("moderation.unblock")
    }

    /**
     * The room's place in [action]'s question when the room has no name: "from this room" ("an owner
     * of this room") and "in this room" take different cases in some languages (Russian).
     */
    fun thisRoom(action: MemberAction): LocalizedText = when (action) {
        MemberAction.SET_OWNER, MemberAction.REMOVE -> text("mobile.member.this_room_from")
        else -> text("mobile.member.this_room")
    }

    /** The question before [action] on [user] in room [room] (the desktop's sentences where it asks); null for one that does not ask. */
    fun question(action: MemberAction, user: String, room: String): LocalizedText? = when (action) {
        MemberAction.SET_OWNER -> text("mobile.member.confirm_owner", "user" to user, "room" to room)
        MemberAction.MUTE -> text("room_panel.confirm_mute", "user" to user, "room" to room)
        MemberAction.REMOVE -> text("room_panel.confirm_remove", "user" to user, "room" to room)
        // The direct room is the person's: it is not named.
        MemberAction.BLOCK -> text("moderation.confirm_block", "user" to user)
        else -> null
    }

    /** The sentence of [action] done on [user] (the desktop's). */
    fun done(action: MemberAction, user: String): LocalizedText = when (action) {
        MemberAction.SET_OWNER -> text("room_panel.done_set_owner", "user" to user)
        MemberAction.REMOVE_OWNER -> text("room_panel.done_unset_owner", "user" to user)
        MemberAction.SET_MODERATOR -> text("room_panel.done_set_moderator", "user" to user)
        MemberAction.REMOVE_MODERATOR -> text("room_panel.done_unset_moderator", "user" to user)
        MemberAction.SET_LEADER -> text("room_panel.done_set_leader", "user" to user)
        MemberAction.REMOVE_LEADER -> text("room_panel.done_unset_leader", "user" to user)
        MemberAction.MUTE -> text("room_panel.done_muted", "user" to user)
        MemberAction.UNMUTE -> text("room_panel.done_unmuted", "user" to user)
        MemberAction.REMOVE -> text("room_panel.done_removed", "user" to user)
        MemberAction.IGNORE -> text("room_panel.done_ignored", "user" to user)
        MemberAction.UNIGNORE -> text("room_panel.done_unignored", "user" to user)
        MemberAction.BLOCK -> text("moderation.done_blocked", "user" to user)
        MemberAction.UNBLOCK -> text("moderation.done_unblocked", "user" to user)
    }

    /**
     * What [action] on [user] ended with ([error] null: done). Where it may have been done all the
     * same ([WriteRules.mayHaveHappened]) the card says so and reads the member again; the app
     * never repeats it. A refusal reads the card again too: it no longer shows what the room holds.
     */
    fun outcome(action: MemberAction, user: String, error: Throwable?): MemberOutcome {
        // Removed: the card read again still carries `member` (the facade does not look at
        // membership), so the actions go as after `NotInRoom`.
        if (error == null) return MemberOutcome(done(action, user), failed = false, readAgain = true, actionsGone = action == MemberAction.REMOVE, membersChanged = true)
        if (error !is FfiException || WriteRules.mayHaveHappened(error)) {
            return MemberOutcome(text("mobile.member.may_have_happened"), failed = true, readAgain = true, membersChanged = true)
        }
        return when (error) {
            is FfiException.Refused -> when (error.refusal) {
                // The member left meanwhile: their actions go, the card stays as it is.
                Refusal.NOT_IN_ROOM -> MemberOutcome(text("mobile.refusal.not_in_room"), failed = true, readAgain = false, actionsGone = true)
                Refusal.LAST_OWNER -> MemberOutcome(text("mobile.refusal.member_last_owner"), failed = true, readAgain = true)
                else -> MemberOutcome(ErrorText.refusal(error.refusal, null), failed = true, readAgain = true)
            }
            is FfiException.NotConnected -> MemberOutcome(text("mobile.admin.not_connected"), failed = true, readAgain = false)
            is FfiException.UnknownRoom -> MemberOutcome(text("mobile.room.closed_gone"), failed = true, readAgain = false, actionsGone = true)
            else -> MemberOutcome(ErrorText.room(error), failed = true, readAgain = false)
        }
    }
}

/** How a sentence of a room's action is said once that room's screens are gone. */
object NoticeRules {
    /**
     * [line] as a notice: on the room's own screens ([onRoom]) as it is; elsewhere prefixed with
     * the room's [name] ("general: Users added"), or as it is when the app holds no name for it.
     */
    fun forRoom(line: LocalizedText, onRoom: Boolean, name: String?): LocalizedText =
        if (onRoom || name.isNullOrEmpty()) line else text("mobile.notice.in_room", "room" to name, "text" to line)
}

/** A sentence the card says after an action: [error] in the error colour, else quiet. */
data class CardLine(val text: LocalizedText, val error: Boolean)

// Adding people

/** The rules of "Add users" (`Room.invite`): docs/mobile.md, "Managing a room's people", item 5 of the host changes. */
object InviteRules {
    /** Names one `invite` takes (`MAX_INVITES` of the Rust code; the bindings do not carry it). */
    const val MAX_INVITES = 50

    /** The sentence of a name the server refused. */
    fun refusal(refusal: Refusal): LocalizedText = when (refusal) {
        Refusal.UNKNOWN_USER -> text("mobile.refusal.unknown_user")
        Refusal.NOT_ALLOWED -> text("mobile.invite.not_allowed")
        else -> text("mobile.invite.refused")
    }

    /** Why the call stopped before its last name ([error]: `InviteStop.error`), in the stop line's words. */
    fun why(error: ErrorInfo): LocalizedText = when (val kind = error.kind) {
        is ErrorKind.RateLimited -> text("mobile.invite.rate_limited")
        is ErrorKind.Refused -> if (kind.refusal == Refusal.NOT_ALLOWED) text("mobile.invite.room_refuses") else ErrorText.refusal(kind.refusal, null)
        ErrorKind.NotConnected -> text("mobile.invite.not_connected")
        ErrorKind.UnknownRoom -> text("mobile.room.closed_gone")
        ErrorKind.NotSignedIn -> text("mobile.error.not_signed_in")
        else -> ErrorText.room(error)
    }

    /** The rate limit's wait in [error], null for another error. */
    fun waitMs(error: ErrorInfo): Long? = ((error.kind as? ErrorKind.RateLimited)?.retryAfterMs)?.toSafeLong()

    /** What the screen shows of [o]: each name where it belongs, by the title it was chosen with ([chosen]). */
    fun report(o: InviteOutcome, chosen: List<Chosen>): InviteReport {
        val titles = chosen.associate { it.username to it.title }
        fun person(u: String) = Chosen(u, titles[u] ?: "@$u")
        val stop = o.stopped
        return InviteReport(
            added = o.added.map(::person),
            failed = o.failed.map { person(it.username) to refusal(it.refusal) },
            stopped = stop?.let { why(it.error) },
            unsure = stop?.unsure?.let(::person),
            notTried = stop?.notTried.orEmpty().map(::person),
            waitMs = stop?.let { waitMs(it.error) },
        )
    }

    /** Whether the members list may have changed: somebody added, or maybe added. */
    fun changedMembers(r: InviteReport): Boolean = r.added.isNotEmpty() || r.unsure != null

    /**
     * A call that answered an error and no outcome: nothing asked ([ErrorKind] of a refusal, not
     * connected, a room gone, an argument), or (any other) it may have added people before it
     * failed.
     */
    fun unsureError(e: Throwable): Boolean {
        val kind = (e as? FfiException)?.let { ErrorText.info(it).kind } ?: return true
        return !(kind is ErrorKind.Refused || kind == ErrorKind.NotConnected || kind == ErrorKind.UnknownRoom ||
            kind == ErrorKind.InvalidArgument || kind == ErrorKind.CleartextNotAllowed || kind == ErrorKind.NotSignedIn)
    }

    /** The sentence of a call that answered an error ([e]). */
    fun error(e: Throwable): LocalizedText {
        if (unsureError(e)) return text("mobile.invite.unsure_all")
        val info = ErrorText.info(e as FfiException)
        return text("mobile.invite.none_added", "why" to why(info))
    }

    /** The outcome [r] in one sentence, above its lists of names: said when the call ended. */
    fun summary(r: InviteReport): LocalizedText =
        away(r, null, r.added.size + r.failed.size + r.notTried.size + if (r.unsure != null) 1 else 0)

    /** What the room's screen says when "Add users" was left before the call ended. */
    fun away(r: InviteReport?, error: Throwable?, total: Int): LocalizedText = when {
        r == null -> error?.let(::error) ?: text("mobile.error.internal")
        r.failed.isEmpty() && r.unsure == null && r.notTried.isEmpty() -> text("room_panel.users_added")
        // The name whose outcome is not known is not counted as not added.
        r.unsure != null -> text("mobile.invite.partly_unsure", "added" to r.added.size, "total" to total)
        else -> text("mobile.invite.partly", "added" to r.added.size, "total" to total)
    }

    /**
     * The outcome [r] of a call that sent [sent], shown over the screen's state [before]: the names
     * [before] still showed as not tried and this call did not send stay not tried (after this
     * call's own), with the longer of the two waits. The earlier lists of added and refused
     * names go: only names never tried must not.
     */
    fun keepNotTried(before: AddState, r: InviteReport, sent: List<Chosen>): InviteReport {
        val sentNames = sent.mapTo(HashSet()) { it.username }
        val mine = r.notTried.mapTo(HashSet()) { it.username }
        val kept = before.report?.notTried.orEmpty().filter { it.username !in sentNames && it.username !in mine }
        if (kept.isEmpty()) return r
        val wait = maxOf(r.waitMs ?: 0, before.waitLeftMs).takeIf { it > 0 }
        return r.copy(notTried = r.notTried + kept, waitMs = wait)
    }

    /** The wait left, as the line under "Try again" says it. */
    fun waitLine(leftMs: Long): LocalizedText = text("mobile.invite.wait", "count" to Countdown.seconds(leftMs).coerceAtLeast(1))
}

/**
 * An invite's outcome as the screen shows it, each name with the title it was chosen by: [added];
 * [failed] each with its sentence; when the call stopped early, [stopped] why, the name that
 * [unsure]ly was added, the names [notTried] ("Try again" sends exactly these), and after a rate
 * limit its wait ([waitMs]).
 */
data class InviteReport(
    val added: List<Chosen> = emptyList(),
    val failed: List<Pair<Chosen, LocalizedText>> = emptyList(),
    val stopped: LocalizedText? = null,
    val unsure: Chosen? = null,
    val notTried: List<Chosen> = emptyList(),
    val waitMs: Long? = null,
) {
    // People's names are never written out.
    override fun toString(): String =
        "InviteReport(added=${added.size}, failed=${failed.size}, stopped=${stopped != null}, unsure=${unsure != null}, notTried=${notTried.size}, wait=$waitMs)"
}

/**
 * The state of "Add users": [busy] while an invite runs; [report] the last outcome; [error] the
 * last call's sentence when it answered no outcome; [waitLeftMs] the rate limit's wait still to
 * pass before "Try again" takes a tap; [tries]: how many calls answered, so that the same answer again is another one.
 */
data class AddState(
    val busy: Boolean = false,
    val report: InviteReport? = null,
    val error: LocalizedText? = null,
    val waitLeftMs: Long = 0,
    val tries: Int = 0,
) {
    override fun toString(): String = "AddState(busy=$busy, report=$report, error=${error != null}, waitLeftMs=$waitLeftMs)"
}

/**
 * "Add users" over the members of room [key] ([PanelKind.ADD_PEOPLE]): the people picker (the
 * find screen's search, [PeoplePicker], at most [InviteRules.MAX_INVITES]) and the invite. "Add"
 * sends the chosen people once ([invite]); the call runs in [actionScope] (the app's): leaving
 * the screen does not stop it, and its outcome is then said by [post] in a sentence. Its outcome
 * shows here while the screen is open; the names sent leave the chips. "Try again" sends exactly
 * the names not tried, on the user's tap, once the rate limit's wait has passed. [membersChanged]
 * after an outcome that added or may have added somebody. Nothing is sent by itself.
 */
class AddPeopleModel(
    val key: OpenRoom,
    private val scope: CoroutineScope,
    pauseMs: Long,
    find: suspend (String) -> FindResults,
    private val log: (String) -> Unit,
    me: () -> String?,
    private val invite: suspend (List<String>) -> InviteOutcome,
    private val actionScope: CoroutineScope,
    private val post: (LocalizedText) -> Unit,
    private val membersChanged: () -> Unit,
    /** How the rate limit's wait passes (tests pass virtual time). */
    private val sleep: suspend (Long) -> Unit = { delay(it) },
) : PanelModel {
    private val lock = Any()
    private var closed = false
    private var waitJob: Job? = null
    private val stateFlow = MutableStateFlow(AddState())

    val picker = PeoplePicker(scope, pauseMs, find, log, InviteRules.MAX_INVITES, me = me)

    val state: StateFlow<AddState> = stateFlow.asStateFlow()

    /** "Add": the people chosen, once; nothing while a call runs, the rate limit's wait runs or nobody is chosen. */
    fun add() = send { picker.chosen.value }

    /**
     * "Try again": exactly the names the last calls did not try (at most [InviteRules.MAX_INVITES]:
     * the rest stay for the next tap), once the wait has passed.
     */
    fun tryAgain() = send { it.report?.notTried.orEmpty().take(InviteRules.MAX_INVITES) }

    /** Sends the names [pick] takes from the state it checks (under [lock]), once. */
    private fun send(pick: (AddState) -> List<Chosen>) {
        val names = synchronized(lock) {
            val s = stateFlow.value
            // During the rate limit's wait neither Add nor Try again sends: the server would stop at once.
            if (closed || s.busy || s.waitLeftMs > 0) return
            val names = pick(s)
            if (names.isEmpty() || names.size > InviteRules.MAX_INVITES) return
            waitJob?.cancel()
            stateFlow.value = s.copy(busy = true, error = null, waitLeftMs = 0)
            names
        }
        actionScope.launch {
            val answer = try {
                Result.success(invite(names.map { it.username }))
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                Result.failure(e)
            }
            val report = answer.getOrNull()?.let { InviteRules.report(it, names) }
            val error = answer.exceptionOrNull()
            if (error != null) log("invite failed: ${error.javaClass.simpleName}")
            if (report?.let(InviteRules::changedMembers) == true || error?.let(InviteRules::unsureError) == true) membersChanged()
            val shown = synchronized(lock) {
                if (closed) return@synchronized false
                if (report != null) {
                    // Every name sent has its place in the outcome: it leaves the chips.
                    names.forEach { picker.remove(it.username) }
                    // Names an earlier call did not try and this one did not send stay "not added yet".
                    val merged = InviteRules.keepNotTried(stateFlow.value, report, names)
                    // The outcome and its wait in one state: "Try again" never takes a tap before the wait.
                    val wait = merged.waitMs?.takeIf { it > 0 } ?: 0
                    stateFlow.value = AddState(report = merged, waitLeftMs = wait, tries = stateFlow.value.tries + 1)
                    if (wait > 0) startWait(wait)
                } else {
                    // Nothing (or not known what) was added: the chips stay for another tap.
                    stateFlow.update { it.copy(busy = false, error = error?.let(InviteRules::error) ?: text("mobile.error.internal"), tries = it.tries + 1) }
                }
                true
            }
            if (!shown) post(InviteRules.away(report, error, names.size))
        }
    }

    /** Under [lock]: counts the rate limit's wait ([ms], shown already) down by the second, for the line that shows it. */
    private fun startWait(ms: Long) {
        waitJob = scope.launch {
            var left = ms
            while (left > 0) {
                val step = minOf(left, 1000L)
                sleep(step)
                left -= step
                synchronized(lock) { stateFlow.update { it.copy(waitLeftMs = left) } }
            }
        }
    }

    override fun close() = synchronized(lock) {
        closed = true
        picker.close()
        scope.cancel()
    }

    override fun toString(): String = "AddPeopleModel(${state.value})"
}

// The invite link

/** The room's invite link as the app holds it: in memory, while its sheet is open; its [url] is never written out. */
class ShownLink(val url: String, val expiresMs: Long?, val usesLeft: ULong?) {
    override fun toString(): String = "ShownLink(expires=${expiresMs != null}, usesLeft=${usesLeft != null})"

    companion object {
        fun of(l: InviteLink): ShownLink = ShownLink(l.url, l.expiresMs, l.usesLeft)
    }
}

/** The invite link's sheet: [link] once read, [loading] while it is asked, [failure] with Retry. */
data class LinkState(
    val link: ShownLink? = null,
    val loading: Boolean = true,
    val failure: LocalizedText? = null,
) {
    override fun toString(): String = "LinkState(link=${link != null}, loading=$loading, failure=${failure != null})"
}

object InviteLinkRules {
    /** The line under the link (the desktop's caption): its expiry ([formatTime]) and the uses left. */
    fun caption(link: ShownLink, formatTime: (Long) -> String): LocalizedText {
        val uses = link.usesLeft?.toLong()?.coerceAtLeast(0)
        val expires = link.expiresMs
        return when {
            expires != null && uses != null -> text("room_panel.link_expires_or_uses", "time" to formatTime(expires), "count" to uses)
            expires != null -> text("room_panel.link_expires", "time" to formatTime(expires))
            uses != null -> text("room_panel.link_uses_left", "count" to uses)
            else -> text("room_panel.link_never_expires")
        }
    }

    /** Why the link could not be had (never the facade's text). */
    fun failure(e: Throwable): LocalizedText {
        val kind = (e as? FfiException)?.let { ErrorText.info(it).kind } ?: return text("mobile.error.internal")
        return when (kind) {
            is ErrorKind.Refused -> ErrorText.refusal(kind.refusal, null)
            is ErrorKind.RateLimited -> ErrorText.rateLimited(kind.retryAfterMs)
            ErrorKind.NotConnected -> text("mobile.invite.not_connected")
            ErrorKind.UnknownRoom -> text("mobile.room.closed_gone")
            else -> ErrorText.room(ErrorText.info(e as FfiException))
        }
    }

    /** The clipboard's extra that keeps the system's preview from showing the link (`ClipDescription.EXTRA_IS_SENSITIVE`, API 33). */
    const val SENSITIVE_EXTRA = "android.content.extra.IS_SENSITIVE"
}

/**
 * The invite link of room [key], in a sheet over the members ([AppCore.openInviteLink]): asked once
 * when it opens ([load]: `Room.invite_link`), again only by Retry. The link lives only here, in
 * memory, until [close] (the sheet dismissed, any change of the navigation): never in the saved
 * state, a log line or a `toString`. After a process death the sheet is not restored. [over]: the
 * navigation it was opened over.
 */
class InviteLinkModel(
    val key: OpenRoom,
    private val scope: CoroutineScope,
    private val load: suspend () -> InviteLink,
    private val log: (String) -> Unit,
    internal val over: NavState? = null,
) {
    private val lock = Any()
    private var asks = 0L
    private var closed = false
    private val stateFlow = MutableStateFlow(LinkState())

    val state: StateFlow<LinkState> = stateFlow.asStateFlow()

    init {
        synchronized(lock) { ask() }
    }

    fun retry() = synchronized(lock) {
        val s = stateFlow.value
        if (closed || s.loading || s.failure == null) return
        ask()
    }

    /** Under [lock]. */
    private fun ask() {
        val mine = ++asks
        stateFlow.value = LinkState(loading = true)
        scope.launch {
            val answer = try {
                Result.success(ShownLink.of(load()))
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                Result.failure(e)
            }
            synchronized(lock) {
                if (mine != asks || closed) return@launch
                answer.fold(
                    onSuccess = { stateFlow.value = LinkState(link = it, loading = false) },
                    onFailure = { e ->
                        log("invite link failed: ${e.javaClass.simpleName}")
                        stateFlow.value = LinkState(loading = false, failure = InviteLinkRules.failure(e))
                    },
                )
            }
        }
    }

    /** Ends the sheet: its call cancelled, the link dropped. */
    fun close() = synchronized(lock) {
        closed = true
        asks++
        stateFlow.value = LinkState(loading = false)
        scope.cancel()
    }

    override fun toString(): String = "InviteLinkModel(${stateFlow.value})"
}
