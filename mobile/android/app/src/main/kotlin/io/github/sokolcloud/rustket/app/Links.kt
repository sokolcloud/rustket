package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.BrowserCompletion
import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.LinkOutcome
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.LoginOutcome

/**
 * Which intents carry a `rocketchat://` link to hand to `Rustket.handle_url`, and only once:
 * not when the activity is recreated with the intent it was started with (rotation, or the
 * process restored after it was killed), not when it is started again from the recent-apps list
 * (the system then repeats the original intent), and not when the intent is already marked
 * handled (the activity replaces its intent with a marked copy).
 */
object LinkGate {
    const val SCHEME = "rocketchat"
    const val ACTION_VIEW = "android.intent.action.VIEW"

    /** `Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY`. */
    const val FLAG_FROM_HISTORY = 0x00100000

    /** The intent extra that marks a link as handled. */
    const val EXTRA_HANDLED = "io.github.sokolcloud.rustket.LINK_HANDLED"

    /**
     * The link to handle, or null. [restored] is true when the activity is created from a
     * saved state (its intent is the old one); a new intent ([android.app.Activity.onNewIntent])
     * is never restored.
     */
    fun linkToHandle(
        action: String?,
        scheme: String?,
        data: String?,
        flags: Int,
        handled: Boolean,
        restored: Boolean,
    ): String? = when {
        restored || handled -> null
        flags and FLAG_FROM_HISTORY != 0 -> null
        action != ACTION_VIEW -> null
        scheme == null || !scheme.equals(SCHEME, ignoreCase = true) -> null
        data.isNullOrEmpty() -> null
        else -> data
    }

    /** The link an Auth Tab ended with, or null: a tab closed before its login came back ([finished] false) has none. */
    fun linkOfTab(finished: Boolean, scheme: String?, data: String?): String? =
        data?.takeIf { finished && it.isNotEmpty() && scheme.equals(SCHEME, ignoreCase = true) }

    /** Whether an address of [scheme] is a page a browser login may open: the address comes from the server's settings. */
    fun isPage(scheme: String?): Boolean =
        scheme.equals("https", ignoreCase = true) || scheme.equals("http", ignoreCase = true)
}

/**
 * A room a link asked for; [AppCore] opens it once its account's list has it ([tmid]: and its
 * thread over it, a notice's action; [messageId]: the message a `rocketchat://room` link names,
 * shown once the room is open).
 */
data class RoomRequest(
    val serverId: String,
    val rid: String?,
    val path: String?,
    val tmid: String? = null,
    val messageId: String? = null,
    /** A notification's tap: a room the list lacks is not asked of the server; the account's list shows instead. */
    val listOnly: Boolean = false,
) {
    // A link's values are never written out.
    override fun toString(): String = "RoomRequest($serverId, rid=${rid != null}, path=${path != null}, tmid=${tmid != null}, message=${messageId != null}, listOnly=$listOnly)"
}

/** What the app does with one `LinkOutcome` (or the error `handle_url` threw). */
data class LinkRoute(
    /** Show this account (its login screen shows a prompt or confirmation from its state). */
    val select: String? = null,
    /** Open "add server" with this address filled in. */
    val addServer: String? = null,
    /** Tell the user. */
    val message: LocalizedText? = null,
    /** Warn in a dialog before anything else. */
    val warning: Warning? = null,
    val room: RoomRequest? = null,
    /** End this account's pending browser login (`cancel_login`): it can no longer finish. */
    val cancelLogin: String? = null,
) {
    data class Warning(val title: LocalizedText, val body: LocalizedText)

    companion object {
        val NOTHING = LinkRoute()
    }
}

object LinkRouter {
    /** [serverLabel] gives the configured address of a server id (for the warning's text). */
    fun route(outcome: LinkOutcome, serverLabel: (String) -> String): LinkRoute = when (outcome) {
        // The account's state shows what follows: signed in, a two-factor prompt or the
        // confirmation (for a SAML link's prompt, its answer is a confirmation).
        is LinkOutcome.Login -> LinkRoute(select = outcome.serverId)
        is LinkOutcome.ConfirmAccount -> LinkRoute(select = outcome.confirmation.serverId)
        is LinkOutcome.LoginCancelled ->
            LinkRoute(select = outcome.serverId, message = text("deeplink.duplicate_token"))
        is LinkOutcome.AuthError ->
            LinkRoute(select = outcome.serverId, message = text("mobile.link.auth_error", "error" to outcome.reason))
        // The room opens once the account's list has it (AppCore.resolve).
        is LinkOutcome.OpenRoom -> LinkRoute(
            select = outcome.serverId,
            room = RoomRequest(outcome.serverId, outcome.rid, outcome.path, messageId = outcome.messageId),
        )
        is LinkOutcome.OfferAddServer -> LinkRoute(addServer = outcome.url)
        is LinkOutcome.OtherOrigin -> LinkRoute(
            warning = LinkRoute.Warning(
                text("deeplink.other_origin_title"),
                text("deeplink.other_origin_body", "link" to outcome.url, "server" to serverLabel(outcome.serverId)),
            ),
        )
        LinkOutcome.Unsupported -> LinkRoute(message = text("app.url_refused"))
        LinkOutcome.Ignored -> LinkRoute.NOTHING
    }

    /**
     * `handle_url` threw [info]. An account link refused for a reason that is not transient
     * keeps its browser login pending but unable to finish: that login is cancelled, if the one
     * that can be meant is clear, and the user is told to start again. A transient failure is
     * only told. [before] and [after]: the accounts with a browser login of ours pending when the
     * link came and when it had failed. The core may have ended the link's own login meanwhile:
     * the one that is left then is another's.
     */
    fun failed(info: ErrorInfo, before: List<String>, after: List<String> = before): LinkRoute = when {
        !ErrorText.worthTelling(info) -> LinkRoute.NOTHING
        ErrorText.transient(info) -> LinkRoute(message = ErrorText.of(info))
        else -> {
            val only = before.singleOrNull()?.takeIf { it in after }
            LinkRoute(
                select = only,
                cancelLogin = only,
                message = text("mobile.link.browser_login_failed", "error" to ErrorText.of(info)),
            )
        }
    }

    /** A login outcome that arrived as a notice: show its account. */
    fun progress(serverId: String, outcome: LoginOutcome): LinkRoute = when (outcome) {
        LoginOutcome.SignedIn, is LoginOutcome.TwoFactorRequired -> LinkRoute(select = serverId)
        is LoginOutcome.ConfirmAccount -> LinkRoute(select = outcome.confirmation.serverId)
    }
}

object BrowserRules {
    /**
     * Whether the account's latest state at hand ([stateRevision], [stateBrowser] =
     * `LoginScreen.browser`) still lets [pending] stand. The state reaches the app after
     * `begin_browser_login` has answered, so a state older than the login
     * ([BrowserPending.sinceRevision]) cannot say the login ended; only a state at or after it
     * without `browser` does.
     */
    fun stillPending(pending: BrowserPending, stateRevision: ULong, stateBrowser: BrowserCompletion?): Boolean =
        stateBrowser != null || stateRevision < pending.sinceRevision

    /**
     * Whether a browser-login URL taken from the queue is still to be opened: the login it
     * belongs to is the one this app started ([pending]) and the account's state does not say
     * it ended ([stillPending]). A URL that waited while the app was in the background may
     * belong to a login that has ended since.
     */
    fun stillOpens(pending: BrowserPending?, url: String, stateRevision: ULong, stateBrowser: BrowserCompletion?): Boolean =
        pending != null && pending.url == url && stillPending(pending, stateRevision, stateBrowser)
}
