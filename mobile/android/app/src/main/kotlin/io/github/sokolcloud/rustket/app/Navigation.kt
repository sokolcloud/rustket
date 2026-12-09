package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.LoginScreen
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

/** What the user chose to look at; the screen itself follows from this and the core's state. */
data class NavState(
    val selected: String? = null,
    val addServer: AddServerRequest? = null,
    val diagnostics: Boolean = false,
    /** The room on screen, over the room list of its account. */
    val room: OpenRoom? = null,
    /** The account screen of this server, over its room list. */
    val accountScreen: String? = null,
    /** The thread on screen, over [room] (only while [room] is its room: [ScreenRules.normal]). */
    val thread: OpenThread? = null,
    /**
     * The third-party notices, over the account screen of this server (only while that is
     * open: [ScreenRules.normal]). Not saved: after a process death the account screen shows.
     */
    val notices: String? = null,
)

/**
 * What survives the process being killed in the background (the activity's saved state): the
 * workspace, the room on screen, the account screen. Ids only, no name.
 */
data class SavedNav(val selected: String?, val room: OpenRoom?, val accountScreen: String?, val thread: OpenThread? = null) {
    companion object {
        fun of(nav: NavState) = SavedNav(nav.selected, nav.room, nav.accountScreen, nav.thread)
    }

    /** [nav] with this restored; a room or account screen only for the restored workspace, a thread only over its room. */
    fun applyTo(nav: NavState): NavState = ScreenRules.normal(
        nav.copy(
            selected = selected,
            room = room?.takeIf { it.serverId == selected },
            accountScreen = accountScreen?.takeIf { it == selected },
            thread = thread,
        ),
    )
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

    /** A thread over its room ([OpenThread]). */
    data class Thread(val serverId: String, val rid: String, val id: String, val tmid: String = id) : Screen {
        val key: OpenThread get() = OpenThread(serverId, rid, id, tmid)
    }

    /** Who is signed in where, sign-out, removing the workspace (signed in or suspended). */
    data class Account(val serverId: String) : Screen

    /** The app's third-party notices, over the account screen. */
    data class Notices(val serverId: String) : Screen

    data class Failed(val serverId: String, val error: ErrorInfo) : Screen

    data object Diagnostics : Screen
}

object ScreenRules {
    /**
     * [nav] with a thread only over its own room (a room left or changed takes its thread
     * along), the notices only over their account screen.
     */
    fun normal(nav: NavState): NavState {
        val n = if (nav.thread == null || nav.thread.room == nav.room) nav else nav.copy(thread = null)
        return if (n.notices == null || n.notices == n.accountScreen) n else n.copy(notices = null)
    }

    /** The thread [nav] holds open (over its room), null when none. */
    fun thread(nav: NavState): OpenThread? = normal(nav).thread

    /** The request shown when there is no server at all. */
    val FIRST_SERVER = AddServerRequest(0, null)

    /** The account on screen: the chosen one while it exists, else the first. */
    fun selected(nav: NavState, accounts: List<String>): String? =
        nav.selected?.takeIf { it in accounts } ?: accounts.firstOrNull()

    /** The entry of [selected] among [accounts] ([id] gives an entry's server id). */
    fun <T> selectedEntry(nav: NavState, accounts: List<T>, id: (T) -> String): T? {
        val selected = selected(nav, accounts.map(id)) ?: return null
        return accounts.firstOrNull { id(it) == selected }
    }

    /**
     * The screen for [nav], the configured [accounts] (ids, in order) and the phase of the
     * selected account ([phase], null while its state is not known yet).
     */
    fun decide(
        start: StartState,
        nav: NavState,
        accounts: List<String>,
        phase: AccountPhase?,
        debug: Boolean,
    ): Screen {
        when (start) {
            StartState.Starting -> return Screen.Starting
            is StartState.Failed -> return Screen.StartFailed(start.error)
            StartState.Started -> Unit
        }
        if (nav.diagnostics && debug) return Screen.Diagnostics
        val id = selected(nav, accounts)
            ?: return Screen.AddServer(nav.addServer ?: FIRST_SERVER, cancellable = false)
        nav.addServer?.let { return Screen.AddServer(it, cancellable = true) }
        return when (phase) {
            null, AccountPhase.Restoring -> Screen.Restoring(id)
            AccountPhase.WaitingForSecrets -> Screen.WaitingForSecrets(id)
            is AccountPhase.SignedOut -> Screen.Login(id)
            AccountPhase.SignedIn, AccountPhase.Suspended -> when {
                nav.accountScreen == id -> if (nav.notices == id) Screen.Notices(id) else Screen.Account(id)
                nav.room?.serverId == id -> nav.thread?.takeIf { it.room == nav.room }
                    ?.let { Screen.Thread(id, it.rid, it.id, it.tmid) }
                    ?: Screen.Room(id, nav.room.rid)
                else -> Screen.Home(id)
            }
            is AccountPhase.Failed -> Screen.Failed(id, phase.error)
        }
    }

    /**
     * The state after the system back button, or null when the app has nothing to close (the
     * system then leaves the app). A login in progress is cancelled by the login screen itself
     * ([LoginRules.backCancelsLogin]).
     */
    fun back(nav: NavState, screen: Screen): NavState? = when (screen) {
        Screen.Diagnostics -> nav.copy(diagnostics = false)
        is Screen.AddServer -> if (screen.cancellable) nav.copy(addServer = null) else null
        is Screen.Room -> nav.copy(room = null, thread = null)
        // Back to the room as it was.
        is Screen.Thread -> nav.copy(thread = null)
        is Screen.Account -> nav.copy(accountScreen = null, notices = null)
        is Screen.Notices -> nav.copy(notices = null)
        // The account's own screens and the start: back leaves the app, as from a home screen.
        Screen.Starting, is Screen.StartFailed, is Screen.Restoring, is Screen.WaitingForSecrets,
        is Screen.Login, is Screen.Home, is Screen.Failed,
        -> null
    }
}

object LoginRules {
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
     * Whether the restoring screen offers "Log out". A sign-out while restoring revokes nothing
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
