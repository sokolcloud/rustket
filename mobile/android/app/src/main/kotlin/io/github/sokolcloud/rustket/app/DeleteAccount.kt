package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.Account
import io.github.sokolcloud.rustket.ffi.DeletionConfirm
import io.github.sokolcloud.rustket.ffi.DeletionOutcome
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.SignedOutReason
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch

/** The facade's deletion of the own account (docs/mobile.md, "Deleting the own account"); tests answer it. */
fun interface DeleteCalls {
    suspend fun delete(secret: String, relinquish: Boolean): DeletionOutcome

    companion object {
        fun of(account: Account): DeleteCalls = DeleteCalls { secret, relinquish -> account.deleteOwnAccount(secret, relinquish) }
    }
}

/**
 * The rooms of a last-owner answer: the ones another member takes over and the ones that are
 * deleted, each with how many more there are past the names (or without a name to show). Never
 * written out: [toString] gives counts.
 */
data class OwnerRooms(
    val newOwner: List<String> = emptyList(),
    val moreNewOwner: Long = 0,
    val removed: List<String> = emptyList(),
    val moreRemoved: Long = 0,
) {
    override fun toString(): String =
        "OwnerRooms(newOwner=${newOwner.size}, moreNewOwner=$moreNewOwner, removed=${removed.size}, moreRemoved=$moreRemoved)"
}

/** How one deletion call ended. */
sealed interface DeleteEnd {
    /** The account is gone on the server and signed out here. */
    data object Deleted : DeleteEnd

    /** Nothing deleted: the person is the last owner of [rooms] and is asked again. */
    data class LastOwner(val rooms: OwnerRooms) : DeleteEnd

    /** The server was removed from the app meanwhile: the sheet closes, nothing is said. */
    data object Stopped : DeleteEnd

    /**
     * Not deleted, or not known: [text] under the field ([atField]) or as the sheet's own line,
     * [notice] when the sheet is closed; [clear]: the field is emptied; [reread]: the profile is
     * read again (the server's setting or what confirms may have changed); [unsure]: it is not
     * known whether the account was deleted.
     */
    data class Failed(
        val text: LocalizedText,
        val notice: LocalizedText = text,
        val atField: Boolean = false,
        val clear: Boolean = false,
        val reread: Boolean = false,
        val unsure: Boolean = false,
    ) : DeleteEnd
}

object DeleteRules {
    /** Whether a gesture may close the sheet of [s] ([SheetRules.closesByGesture]). */
    fun closesByGesture(s: DeletionState): Boolean = SheetRules.closesByGesture(s.sending, listOf(s.secret))

    /** The label of the one field. */
    fun fieldLabel(confirm: DeletionConfirm): LocalizedText = when (confirm) {
        DeletionConfirm.PASSWORD -> text("legal.delete_password")
        DeletionConfirm.USERNAME -> text("legal.delete_username")
    }

    /** Whether the field is a secure one (hidden, a show toggle, no copy or cut), emptied in the background: a password's. */
    fun secure(confirm: DeletionConfirm): Boolean = when (confirm) {
        DeletionConfirm.PASSWORD -> true
        DeletionConfirm.USERNAME -> false
    }

    /** [new] as an edit of [old], cut to the bound of the credentials sheet's current password. */
    fun fit(old: String, new: String): String = CredentialRules.fit(InputKind.CURRENT_PASSWORD, old, new)

    /**
     * What a call confirms with: a user name that differs from the [own] one only in letter case
     * or by spaces around it goes out as the server spells it (it compares the exact name); a
     * password as typed.
     */
    fun confirmation(confirm: DeletionConfirm, typed: String, own: String?): String = when (confirm) {
        DeletionConfirm.PASSWORD -> typed
        DeletionConfirm.USERNAME -> own?.takeIf { it.equals(typed.trim(), ignoreCase = true) } ?: typed
    }

    /** "Delete account" and "Delete anyway" take a tap: something typed, no call under way, [takes] the profile screen's one write slot. */
    fun canSubmit(s: DeletionState, takes: Boolean): Boolean = s.open && !s.sending && takes && s.secret.isNotBlank()

    /** The server stopped allowing it while the sheet was open: the sheet says only that. */
    fun switchedOff(s: DeletionState, screen: ProfileState): Boolean = !s.sending && screen.profile?.deletion?.allowed == false

    /** Why the button is off though something may be typed, for a line in the sheet; null when nothing holds it back. */
    fun heldBack(s: DeletionState, screen: ProfileState): LocalizedText? {
        val profile = screen.profile
        return when {
            s.sending -> null
            !screen.connected -> text("mobile.invite.not_connected")
            profile == null -> screen.readFailure ?: if (screen.loading) null else text("mobile.invite.not_connected")
            !profile.canSend -> text("mobile.invite.not_connected")
            else -> screen.busy?.let(CredentialRules::busyText)
        }
    }

    /**
     * The warning of a last owner, line by line: the sentence, then the rooms another member takes
     * over and the rooms that are deleted, each line with its own "and 5 more". Rooms without a
     * name to show are counted. When the server told of no room, a line says that each may be
     * deleted: a deletion of rooms is always said.
     */
    fun ownerLines(rooms: OwnerRooms): List<LocalizedText> = buildList {
        add(text("legal.delete_last_owner"))
        listed(rooms.newOwner, rooms.moreNewOwner)?.let { add(text("legal.delete_rooms_new_owner", "rooms" to it)) }
        listed(rooms.removed, rooms.moreRemoved)?.let { add(text("legal.delete_rooms_removed", "rooms" to it)) }
        if (size == 1) add(text("mobile.delete.rooms_not_named"))
    }

    /** One list's names and its rest; null: no such room. */
    private fun listed(names: List<String>, more: Long): Any? {
        val joined = names.joinToString(", ")
        return when {
            names.isEmpty() && more <= 0 -> null
            names.isEmpty() -> text("mobile.delete.unnamed_rooms", "count" to more)
            more > 0 -> text("mobile.delete.more_rooms", "rooms" to joined, "count" to more)
            else -> joined
        }
    }

    /** The facade's record: each list with its own count of the rooms it leaves out. */
    private fun rooms(outcome: DeletionOutcome.LastOwner): OwnerRooms =
        OwnerRooms(outcome.newOwner, outcome.moreNewOwner.toLong(), outcome.removed, outcome.moreRemoved.toLong())

    /** What the facade answered. */
    fun end(outcome: DeletionOutcome): DeleteEnd = when (outcome) {
        DeletionOutcome.Deleted -> DeleteEnd.Deleted
        is DeletionOutcome.LastOwner -> DeleteEnd.LastOwner(rooms(outcome))
    }

    private val unknown = DeleteEnd.Failed(text("mobile.delete.unknown"), clear = true, unsure = true)

    private fun failed(why: LocalizedText): LocalizedText = text("legal.delete_failed", "error" to why)

    /**
     * What the facade threw for a call confirmed by [confirm]. `Network`, `Timeout`, `Server`,
     * `Internal`, `Tls` (it can fail after the request was written; a refused certificate cannot)
     * and anything that is not the facade's: the outcome is not known. `Unauthorized` too: the
     * token is no longer valid, perhaps after an earlier deletion whose answer was lost.
     */
    fun end(confirm: DeletionConfirm, e: Throwable): DeleteEnd {
        val info = (e as? FfiException)?.let { ErrorText.info(it) } ?: return unknown
        fun other(why: LocalizedText) = DeleteEnd.Failed(failed(why))
        return when (val k = info.kind) {
            ErrorKind.Network, ErrorKind.Timeout, ErrorKind.Server, ErrorKind.Internal, ErrorKind.Tls, is ErrorKind.Unauthorized -> unknown
            ErrorKind.AccountStopped -> DeleteEnd.Stopped
            ErrorKind.TwoFactorInvalid -> wrong(confirm)
            is ErrorKind.Refused -> when (k.refusal) {
                Refusal.NOT_ALLOWED -> DeleteEnd.Failed(text("legal.delete_not_allowed"), clear = true, reread = true)
                else -> ErrorText.refusal(k.refusal, null).let { DeleteEnd.Failed(it, notice = failed(it)) }
            }
            ErrorKind.NotConnected -> text("mobile.admin.not_connected").let { DeleteEnd.Failed(it, notice = failed(it)) }
            // The one argument the app can get wrong: over the facade's 1,024 bytes.
            ErrorKind.InvalidArgument -> when (confirm) {
                DeletionConfirm.PASSWORD -> text("mobile.profile.password_too_long").let { DeleteEnd.Failed(it, notice = failed(it), atField = true) }
                DeletionConfirm.USERNAME -> wrong(confirm)
            }
            ErrorKind.Unsupported, ErrorKind.NotInitialized, ErrorKind.InvalidUrl, is ErrorKind.Certificate,
            ErrorKind.NotRocketChat, is ErrorKind.RateLimited, ErrorKind.NoLoginInProgress, ErrorKind.NotSignedIn,
            ErrorKind.UnknownServer, ErrorKind.UnknownRoom, is ErrorKind.ServerExists, ErrorKind.EncryptionRequired,
            is ErrorKind.MessageTooLong, ErrorKind.Cancelled, ErrorKind.CleartextNotAllowed, is ErrorKind.Storage,
            -> other(ErrorText.room(info))
        }
    }

    /**
     * A wrong confirmation: a password is emptied, a user name stays to be corrected. The profile
     * is read again: what confirms may be another by now ([confirmBy]).
     */
    private fun wrong(confirm: DeletionConfirm): DeleteEnd.Failed {
        val why = when (confirm) {
            DeletionConfirm.PASSWORD -> text("legal.delete_wrong_password")
            DeletionConfirm.USERNAME -> text("legal.delete_wrong_username")
        }
        return DeleteEnd.Failed(why, notice = failed(why), atField = true, clear = secure(confirm), reread = true)
    }

    /** The open sheet after its call ended; [away]: the app's screens went to the background meanwhile. */
    fun after(s: DeletionState, end: DeleteEnd, away: Boolean = false): DeletionState = when (end) {
        DeleteEnd.Deleted, DeleteEnd.Stopped -> DeletionState(visit = s.visit)
        is DeleteEnd.LastOwner -> {
            val answered = s.copy(sending = false, error = null, said = null)
            // The warning does not outlive a trip to the background ([hidden]), nor does it wait
            // there: the server is asked again.
            if (away) answered.copy(owner = null, said = text("legal.delete_last_owner")) else answered.copy(owner = end.rooms)
        }
        is DeleteEnd.Failed -> s.copy(
            sending = false,
            secret = if (end.clear) "" else s.secret,
            // The warning stays only while its button still has what it sends and nothing is said at the field.
            owner = s.owner?.takeUnless { end.clear || end.atField },
            error = end.text.takeIf { end.atField },
            said = end.text.takeUnless { end.atField },
        )
    }

    /**
     * The sheet once the profile names [confirm]: the user's own record can arrive under an open
     * sheet (a start from saved data) and show that there is no password. Then the field asks for
     * the other text, and what was typed for the first goes, with what was said about it. A call
     * under way is waited for.
     */
    fun confirmBy(s: DeletionState, confirm: DeletionConfirm): DeletionState =
        if (!s.open || s.sending || s.confirm == confirm) s else DeletionState(open = true, visit = s.visit, confirm = confirm, hidden = s.hidden)

    /** What is said once the sheet is closed; null: nothing, or said by the deletion's own path ([DeleteEnd.Deleted]). */
    fun notice(end: DeleteEnd): LocalizedText? = when (end) {
        DeleteEnd.Deleted, DeleteEnd.Stopped -> null
        is DeleteEnd.LastOwner -> failed(text("legal.delete_last_owner"))
        is DeleteEnd.Failed -> end.notice
    }

    /**
     * The sheet after the app's screens went to the background: a password goes, and the warning
     * goes for both texts (the rooms may be others by the time the person is back: the server is
     * asked again).
     */
    fun hidden(s: DeletionState): DeletionState = s.copy(
        hidden = s.hidden + 1,
        secret = if (secure(s.confirm)) "" else s.secret,
        cleared = s.cleared || secure(s.confirm) && s.secret.isNotEmpty(),
        owner = null,
        said = if (s.owner != null && !s.sending) text("legal.delete_last_owner") else s.said,
    )

    /**
     * Whether it is not known that the account still exists, after a call that ended with [end]
     * ([before]: until then). Once open it stays open until the account is known to be deleted (or
     * somebody signs in): also a wrong password or a last owner's rooms prove only that the user
     * was still there, and the server removes the user last, when an earlier deletion has erased
     * the rooms' files.
     */
    fun unsure(before: Boolean, end: DeleteEnd): Boolean = when (end) {
        DeleteEnd.Deleted -> false
        is DeleteEnd.LastOwner, DeleteEnd.Stopped -> before
        is DeleteEnd.Failed -> before || end.unsure
    }

    /**
     * The login screen's line after a sign-out: the deletion's own words when it ended the
     * account's session ([deleted], whatever [reason] the server gave); that it runs while it is
     * still to answer ([running]); after an outcome that is not known ([unsure]) both that and the
     * server's end of the session; else the line of any sign-out ([KeyRules.signedOutLine]).
     */
    fun signedOutLine(deleted: Boolean, running: Boolean, unsure: Boolean, reason: SignedOutReason?, keysReset: Boolean): LocalizedText? = when {
        deleted -> text("legal.delete_done")
        running -> text("mobile.delete.running")
        unsure && reason != null && !keysReset -> text("mobile.delete.signed_out")
        else -> KeyRules.signedOutLine(reason, keysReset)
    }

    /** Whether the login screen of [serverId] is what a signed-out account shows in [nav] now ([accounts]: the server ids). */
    fun showsLogin(nav: NavState, accounts: List<String>, serverId: String): Boolean =
        ScreenRules.selected(nav, accounts) == serverId && nav.addServer == null && !nav.diagnostics
}

/**
 * The sheet that deletes the own account, over the profile screen: one field ([DeletionConfirm]),
 * one call per tap ([submit]) in the profile screen's one write slot
 * ([ProfileModel.beginCredential]) and in [actionScope] (the app's), so that closing the sheet
 * does not stop it; its end then comes by [post]. A last owner of rooms is asked again
 * ([DeletionState.owner]) and the second call takes the same typed text. Never sent again by the
 * app. [deleted]: the account is gone; [ended]: any other end, answering whether it is said
 * already, so that no notice comes from here (both called before [running] turns false).
 *
 * What was typed lives only here, in memory: never saved, logged or written out, gone when the
 * sheet closes and with the deletion, and a password also when the app's screens go to the
 * background ([background]). A rotation keeps it; a process death does not.
 */
class DeleteModel(
    private val calls: DeleteCalls,
    private val profile: ProfileModel,
    private val actionScope: CoroutineScope,
    private val post: (LocalizedText) -> Unit,
    private val log: (String) -> Unit,
    private val deleted: () -> Unit,
    private val ended: (DeleteEnd) -> Boolean,
) {
    private val lock = Any()
    private var visits = 0L
    private val stateFlow = MutableStateFlow(DeletionState())
    private val runningFlow = MutableStateFlow(false)

    val state: StateFlow<DeletionState> = stateFlow.asStateFlow()

    /** A deletion is on its way, whether or not its sheet is still open. */
    val running: StateFlow<Boolean> = runningFlow.asStateFlow()

    /** Opens the sheet; one already open stays as it is, and none opens while a deletion runs. */
    fun open(confirm: DeletionConfirm): Unit = synchronized(lock) {
        if (stateFlow.value.open || runningFlow.value) return
        stateFlow.value = DeletionState(open = true, visit = ++visits, confirm = confirm)
    }

    /** Closes the sheet: what was typed goes; a call under way goes on (its end comes as a notice). */
    fun close(): Unit = synchronized(lock) {
        val s = stateFlow.value
        if (s.open) stateFlow.value = DeletionState(visit = s.visit)
    }

    /** The navigation's collector: closes the sheet unless [shown], read under the lock ([CredentialModel.closeUnless]). */
    fun closeUnless(shown: () -> Boolean): Unit = synchronized(lock) { if (!shown()) close() }

    /** "Cancel": from the last owner's warning back to the emptied field, else the sheet closes. Not while a call runs. */
    fun cancel(): Unit = synchronized(lock) {
        val s = stateFlow.value
        if (!s.open || s.sending) return
        if (s.owner == null) close() else stateFlow.value = s.copy(owner = null, secret = "", error = null, said = null)
    }

    /** The app's screens went to the background ([DeleteRules.hidden]); the sheet and a call under way stay. */
    fun background(): Unit = synchronized(lock) {
        val s = stateFlow.value
        if (s.open) stateFlow.value = DeleteRules.hidden(s)
    }

    /**
     * The person changed the field to [text]; false when the sheet does not take it now (closed, a
     * call runs, the warning is shown) or the field was [drawn] for the other text: a password
     * never goes into the user name's plain field.
     */
    fun type(text: String, drawn: DeletionConfirm? = null): Boolean = synchronized(lock) {
        val s = stateFlow.value
        if (drawn != null && drawn != s.confirm) return false
        if (!s.open || s.sending || s.owner != null) return false
        stateFlow.value = s.copy(secret = DeleteRules.fit(s.secret, text), error = null, said = null, cleared = false)
        true
    }

    /** Follows what the profile says confirms the deletion ([DeleteRules.confirmBy]), as long as it runs. */
    suspend fun followProfile(): Unit = profile.state.map { it.profile?.deletion?.confirm }.distinctUntilChanged().collect { follow() }

    /** The profile's word as it is now, under the lock: a late pass cannot bring an older one back. */
    private fun follow(): Unit = synchronized(lock) {
        val confirm = profile.state.value.profile?.deletion?.confirm ?: return
        stateFlow.value = DeleteRules.confirmBy(stateFlow.value, confirm)
    }

    /**
     * "Delete account", or "Delete anyway" under the last owner's warning ([relinquish]): one call.
     * A tap on a button that no longer fits the sheet (drawn before the warning came or went) sends
     * nothing.
     */
    fun submit(relinquish: Boolean) {
        val secret: String
        val confirm: DeletionConfirm
        val visit: Long
        val hidden: Long
        synchronized(lock) {
            val s = stateFlow.value
            if (relinquish != (s.owner != null)) return
            // The profile screen's slot is taken at once by beginCredential, whose answer alone decides.
            if (runningFlow.value || !DeleteRules.canSubmit(s, takes = true) || !profile.beginCredential(ProfileWrite.DELETE)) return
            secret = DeleteRules.confirmation(s.confirm, s.secret, profile.state.value.profile?.username)
            confirm = s.confirm
            visit = s.visit
            hidden = s.hidden
            runningFlow.value = true
            stateFlow.value = s.copy(sending = true, error = null, said = null)
        }
        actionScope.launch {
            try {
                val end = try {
                    DeleteRules.end(calls.delete(secret, relinquish))
                } catch (e: CancellationException) {
                    throw e
                } catch (e: Exception) {
                    // Only the kind: never a value.
                    log("own account deletion failed: ${e.javaClass.simpleName}")
                    DeleteRules.end(confirm, e)
                }
                finish(visit, hidden, end)
            } finally {
                profile.endCredential(ProfileWrite.DELETE, null)
                runningFlow.value = false
            }
        }
    }

    private fun finish(visit: Long, hidden: Long, end: DeleteEnd) {
        val here = synchronized(lock) {
            val s = stateFlow.value
            (s.open && s.visit == visit).also { if (it) stateFlow.value = DeleteRules.after(s, end, away = s.hidden != hidden) }
        }
        // What confirms may have changed while the call ran.
        follow()
        if (end is DeleteEnd.Failed && end.reread) profile.stateChanged()
        if (end == DeleteEnd.Deleted) return deleted()
        val told = ended(end)
        if (!here && !told) DeleteRules.notice(end)?.let(post)
    }

    override fun toString(): String = "DeleteModel(${stateFlow.value}, running=${runningFlow.value})"
}

/**
 * The deletion's sheet: [open] and its [visit]; what the field asks for ([confirm]) and what was
 * typed ([secret]); [sending] the call; [owner]: the rooms of a last owner, whose warning
 * replaces the field; how the call ended: [error] at the field or [said], the sheet's own line;
 * [hidden]: how many times the app's screens went to the background (the field starts again);
 * [cleared]: that emptied a password, until the next letter.
 */
data class DeletionState(
    val open: Boolean = false,
    val visit: Long = 0,
    val confirm: DeletionConfirm = DeletionConfirm.PASSWORD,
    val secret: String = "",
    val sending: Boolean = false,
    val owner: OwnerRooms? = null,
    val error: LocalizedText? = null,
    val said: LocalizedText? = null,
    val hidden: Long = 0,
    val cleared: Boolean = false,
) {
    // What was typed and the rooms' names are never written out.
    override fun toString(): String =
        "DeletionState(open=$open, visit=$visit, confirm=$confirm, filled=${secret.isNotEmpty()}, sending=$sending, owner=$owner, " +
            "error=${error?.key}, said=${said?.key}, hidden=$hidden, cleared=$cleared)"
}
