package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.PushNote
import io.github.sokolcloud.rustket.ffi.PushNoteKind
import io.github.sokolcloud.rustket.ffi.PushState
import io.github.sokolcloud.rustket.ffi.PushStatus
import io.github.sokolcloud.rustket.ffi.PushTokenKind
import io.github.sokolcloud.rustket.ffi.Rustket
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.TimeoutCancellationException
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.completeWith
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeout

// Push notifications (docs/mobile.md, Push notifications). Nothing of a push (title, text, name,
// id) and nothing of the device token reaches a log line, a saved state or a toString(): the
// classes that carry them say only their kind.

/**
 * The four Firebase values a build was given (`RUSTKET_FCM_*`, BuildConfig). With all four the
 * app sets Firebase up itself when a token is wanted ([PushTokens]); with any missing it never touches
 * Firebase.
 */
class PushConfig(val appId: String, val apiKey: String, val projectId: String, val senderId: String) {
    val configured: Boolean = listOf(appId, apiKey, projectId, senderId).all { it.isNotBlank() }

    override fun toString(): String = "PushConfig(configured=$configured)"
}

/** Firebase's token and installation calls ([io.github.sokolcloud.rustket.push.FirebasePush]; tests fake it). */
interface PushMessaging {
    /** The device token (Firebase sets itself up first). */
    suspend fun token(): String

    /** Deletes the device token at Firebase, so that a cleared registration sticks. */
    suspend fun deleteToken()

    /** Deletes the Firebase installation (its ID at Google); a token asked for later makes a new one. */
    suspend fun deleteInstallation()
}

/** The facade's push calls (tests answer them). */
interface PushCalls {
    suspend fun setToken(token: String)

    suspend fun clearToken()

    /** `Rustket.push_note`: the push read for display and the account it is for; null: not shown. */
    fun note(data: Map<String, String>): PushNote?

    /** `Rustket.push_expected`: whether an account is here that a push can be for. */
    fun expected(): Boolean

    /** Whether more than one account is here that a push can be for; [data] is a push that [note] read. */
    fun several(data: Map<String, String>): Boolean

    companion object {
        /** [appName]: the app's package name, which Rustket's gateway routes by. */
        fun of(rustket: Rustket, appName: String): PushCalls = object : PushCalls {
            override suspend fun setToken(token: String) = rustket.setPushToken(PushTokenKind.FCM, token, appName)

            override suspend fun clearToken() = rustket.clearPushToken()

            override fun note(data: Map<String, String>): PushNote? = rustket.pushNote(data)

            override fun expected(): Boolean = rustket.pushExpected()

            // A push that names no user is read only where exactly one account can get it.
            override fun several(data: Map<String, String>): Boolean = rustket.pushNote(data - "userId") == null
        }
    }
}

/** The app's notifications as the system holds them: one per tag, id 0. */
interface NotificationShelf {
    fun activeTags(): List<String>

    /**
     * The tags of [activeTags], each with when the newest push it holds was sent ([PushRules.newest]),
     * read from the notification itself: it outlives the process. Null: not known.
     */
    fun newest(): Map<String, Long?>

    fun cancel(tag: String)
}

/**
 * What the app keeps on the device about push: whether it asked for the permission once, whether
 * Firebase may hold a token of this installation, and whether a clear of the token still waits for
 * Firebase's deletes. Never the token.
 */
interface PushPrefs {
    fun permissionAsked(): Boolean

    fun markPermissionAsked()

    /**
     * This installation may hold a token at Firebase: set before the first request, unset when a
     * clear completed. Never written: true (an earlier version of the app may have asked for one).
     */
    fun mayHoldToken(): Boolean

    /** Stored before it returns. */
    fun setMayHoldToken(may: Boolean)

    /** A clear (no token is wanted any more) was begun and Firebase's deletes have not yet both succeeded. */
    fun clearPending(): Boolean

    fun setClearPending(pending: Boolean)

    /**
     * An account was signed out of or removed and its server did not confirm it: the token may
     * still be registered there and is to be replaced by a new one ([PushTokens.leaving]).
     */
    fun renewPending(): Boolean

    /** Stored before it returns. */
    fun setRenewPending(pending: Boolean)

    /** The notifications ([PushTap.dataFor]) whose reply is running. */
    fun replying(): Set<String>

    /** Stored before it returns. */
    fun setReplying(tags: Set<String>)

    /** Notifications are being switched off: marks the clear before it begins; with nothing held there is none. */
    fun markClear() {
        if (mayHoldToken()) setClearPending(true)
    }

    /**
     * At the process's start, before the core's directories are made: an app that never ran here
     * ([ranBefore] false: a new installation) holds no token, so nothing is ever cleared for it.
     */
    fun processStarted(ranBefore: Boolean) {
        if (!ranBefore) setMayHoldToken(false)
    }
}

/** The platform's side of push (Android's notifications and Firebase); tests fake it. */
interface PushPlatform {
    /** The build has the four Firebase values ([PushConfig.configured]). */
    val configured: Boolean

    /** Whether the system lets the app show notifications now (permission, app not blocked). */
    fun allowed(): Boolean

    /** Whether a token asked for now could bring a push: Firebase delivers through Google Play services. */
    fun delivers(): Boolean = true

    /** Whether asking for the permission makes sense now: Android 13 or later, not granted. */
    fun mayAsk(): Boolean

    /** Firebase's calls; asked only when configured, for a token wanted or one to delete. */
    fun messaging(): PushMessaging

    val shelf: NotificationShelf

    val prefs: PushPrefs

    /** Shows [shown] (the line added to its room's notification, unless that shows its message already). */
    fun show(shown: PushShown)

    /**
     * Posts notification [tag] again, silently, with [line] at its end; of one that is not shown any more a
     * new one with that line alone, unless it was sent. [act]: null for the buttons it has.
     */
    fun answer(tag: String, act: PushAct?, line: ActionResult.Line)

    companion object {
        /** No Firebase and no notifications (tests, or a platform without them). */
        val NONE: PushPlatform = object : PushPlatform {
            override val configured = false

            override fun allowed() = false

            override fun mayAsk() = false

            override fun messaging(): PushMessaging = throw IllegalStateException("no push in this build")

            override val shelf = object : NotificationShelf {
                override fun activeTags() = emptyList<String>()

                override fun newest() = emptyMap<String, Long?>()

                override fun cancel(tag: String) = Unit
            }

            override val prefs = object : PushPrefs {
                override fun permissionAsked() = true

                override fun markPermissionAsked() = Unit

                override fun mayHoldToken() = false

                override fun setMayHoldToken(may: Boolean) = Unit

                override fun clearPending() = false

                override fun setClearPending(pending: Boolean) = Unit

                override fun renewPending() = false

                override fun setRenewPending(pending: Boolean) = Unit

                override fun replying() = emptySet<String>()

                override fun setReplying(tags: Set<String>) = Unit
            }

            override fun show(shown: PushShown) = Unit

            override fun answer(tag: String, act: PushAct?, line: ActionResult.Line) = Unit
        }
    }
}

/**
 * The device token's way into the facade (decision 3 of the push brief). A token is wanted while
 * the core has started, the build is [configured], the switch is on, an account is signed in
 * ([signedIn]) and the system allows notifications ([allowed]); both are read at each event, and
 * again before the token is asked when that had to wait. Then it is asked for and given with
 * `set_push_token`: at the start, at each return to the foreground ([check]), when the switch is
 * turned on, when the first account signs in ([accountsChanged]) and whenever Firebase reports a
 * new one ([newToken]: only a signal, the current token is asked for then, since the reported one
 * may have been deleted meanwhile). It is not asked for where no push can arrive ([delivers]).
 *
 * While only the accounts can decide and [signedIn] is not known (an account is still being
 * restored) nothing is asked and nothing is cleared; [accountsChanged] follows when it is.
 *
 * The device remembers whether this installation may hold a token at Firebase
 * ([PushPrefs.mayHoldToken]): marked before the first request, unmarked when a clear completed.
 * Not wanted and marked: the token is cleared in the facade, then the token and the installation
 * are deleted at Firebase, whatever this process believes it gave. Not wanted and not marked:
 * nothing touches Firebase.
 *
 * A clear is also marked itself ([PushPrefs.clearPending]) before it begins (at the [switch] call
 * for a switch from on to off, so that a process ending before the event is handled leaves the
 * mark) and unmarked only once both deletes succeeded or a token was given again (never when one
 * is merely wanted): while marked and no token is wanted, the start and each check clear again
 * (one try each), in this process or the next; while marked and a token is wanted, the deletes are
 * made again before the token is asked, except when only [newToken] asks for it.
 *
 * A sign-out or removal that its server did not confirm leaves the token registered there: it is
 * replaced ([leaving], [PushPrefs.renewPending]) by the same deletes before a token is asked, at
 * once and, until both succeeded, at each start and check; then every account that is left
 * registers the new one.
 *
 * Each Firebase call is waited for at most [firebaseTimeoutMs] (run out: a failure). Firebase does
 * not order its calls and none can be stopped, so one given up goes on there, and the next call
 * waits for its end first, as long again; if that runs out too, the next call fails without being
 * made and the marks stay. The late answer itself is not used: a token made late comes through
 * [newToken], and is cleared at once when none is wanted. A failed or cancelled call ends only its
 * event. Events are handled one at a time, in order, on [scope]. The token is never logged or kept
 * here.
 */
class PushTokens(
    private val scope: CoroutineScope,
    private val configured: Boolean,
    private val allowed: () -> Boolean,
    /** Whether an account is signed in; null while that is not known yet ([PushAccounts.signedIn]). */
    private val signedIn: () -> Boolean?,
    private val messaging: () -> PushMessaging,
    private val calls: PushCalls,
    private val prefs: PushPrefs,
    /** Whether a token asked for now could bring a push ([PushPlatform.delivers]). */
    private val delivers: () -> Boolean = { true },
    private val firebaseTimeoutMs: Long = FIREBASE_TIMEOUT_MS,
    /** Each event as it is handled (tests read what the flow carries). */
    private val trace: (Any) -> Unit = {},
    private val log: (String) -> Unit = {},
) {
    private sealed interface Event {
        data object Started : Event

        data class Switch(val on: Boolean) : Event

        data object Check : Event

        data object Accounts : Event

        data object NewToken : Event

        /** A server did not confirm a sign-out. */
        data object Renew : Event
    }

    private val events = Channel<Event>(Channel.UNLIMITED)
    private var started = false
    private var switchOn: Boolean? = null

    /** The facade holds a token given since the last event that asked, cleared or could not decide. */
    private var given = false

    /** The last [switch] call's value, known before its event is handled. */
    @Volatile private var lastSwitchCall: Boolean? = null

    /** Sign-outs under way, and whether the token is to be replaced whatever they end with; under this object's lock. */
    private var leaving = 0
    private var renewOwed = false

    /** The last Firebase call, which may have been given up and still run there; not its result. */
    private var last: Job? = null

    init {
        scope.launch {
            for (e in events) {
                trace(e)
                try {
                    handle(e)
                } catch (e: CancellationException) {
                    // The scope's end stops the flow; a call that was cancelled ends only its event.
                    if (!isActive) throw e
                    log("push token: ${e.javaClass.simpleName}")
                } catch (e: Exception) {
                    log("push token: ${e.javaClass.simpleName}")
                }
            }
        }
    }

    override fun toString(): String = "PushTokens(started=$started, switch=$switchOn, given=$given)"

    fun started() {
        events.trySend(Event.Started)
    }

    fun switch(on: Boolean) {
        // From on to off: marked now, before the event waits its turn (the process may end first).
        if (configured && lastSwitchCall == true && !on) prefs.markClear()
        lastSwitchCall = on
        events.trySend(Event.Switch(on))
    }

    /** The app came to the foreground, or the permission was answered: the conditions are read again. */
    fun check() {
        events.trySend(Event.Check)
    }

    /** What [signedIn] answers may have changed (a sign-in, a sign-out, a removed server, a restored account). */
    fun accountsChanged() {
        events.trySend(Event.Accounts)
    }

    /** Firebase's `onNewToken`: it made a token, which may be deleted before this event is handled. */
    fun newToken() {
        events.trySend(Event.NewToken)
    }

    /**
     * An account is being signed out of or removed: marked before it begins, so that a process that
     * ends meanwhile replaces the token at its next start. The result ends it: whether the server
     * confirmed that the token is not registered there any more.
     */
    fun leaving(): (confirmed: Boolean) -> Unit {
        if (!configured || !prefs.mayHoldToken()) return {}
        synchronized(this) {
            if (leaving++ == 0) renewOwed = prefs.renewPending()
            prefs.setRenewPending(true)
        }
        return { confirmed ->
            synchronized(this) {
                leaving--
                if (!confirmed) renewOwed = true
                if (leaving == 0 && !renewOwed) prefs.setRenewPending(false)
            }
            if (!confirmed) events.trySend(Event.Renew)
        }
    }

    /** Whether the token is to be replaced now; not while its server may still confirm. */
    private fun renewDue(): Boolean = synchronized(this) { if (leaving > 0) renewOwed else prefs.renewPending() }

    private suspend fun handle(e: Event) {
        when (e) {
            Event.Started -> started = true
            is Event.Switch -> switchOn = e.on
            // Firebase holds one now, whoever asked.
            Event.NewToken -> markHeld()
            Event.Check, Event.Accounts, Event.Renew -> Unit
        }
        if (!started || !configured) return
        if (switchOn == null) return
        when (wanted()) {
            // Not decided: what this event would have asked is asked when the accounts are known.
            null -> if (e != Event.Accounts) given = false
            true -> when {
                // Without the repeated deletes: they would make Firebase report a new token, and so
                // repeat themselves for as long as the facade refuses it.
                e == Event.NewToken -> ask(clearFirst = false)
                // Another account signed in or out while one stays signed in: nothing changes.
                (e == Event.Accounts || e == Event.Renew) && given && !renewDue() -> Unit
                else -> ask()
            }
            false -> if (prefs.mayHoldToken() || prefs.clearPending()) clear()
        }
    }

    /** Whether a token is wanted now; null while only the accounts can say and are not known yet. */
    private fun wanted(): Boolean? =
        PushAccounts.wanted(on = switchOn == true && lastSwitchCall != false, allowed, signedIn)

    private suspend fun ask(clearFirst: Boolean = prefs.clearPending() || renewDue()) {
        given = false
        if (clearFirst || last?.isCompleted == false) {
            lastEnded()
            // A clear not confirmed is made again first.
            if (clearFirst) deleteAtFirebase()
            // Minutes may have passed. What changed meanwhile has its own event, which clears.
            if (wanted() != true) return
        }
        if (!delivers()) return
        markHeld()
        give(firebase { messaging().token() })
    }

    /** Written before the token is asked for, so that a process ending meanwhile leaves the mark. */
    private fun markHeld() {
        if (configured && !prefs.mayHoldToken()) prefs.setMayHoldToken(true)
    }

    /** The token first: deleting it needs the installation, and would make a new one. */
    private suspend fun deleteAtFirebase() {
        // One that is owed only from here on may have registered the token anew: its event follows.
        synchronized(this) { renewOwed = false }
        try {
            firebase { messaging().deleteToken() }
            firebase { messaging().deleteInstallation() }
        } catch (e: Exception) {
            synchronized(this) { if (prefs.renewPending()) renewOwed = true }
            throw e
        }
        synchronized(this) { if (leaving == 0 && !renewOwed) prefs.setRenewPending(false) }
    }

    /**
     * A Firebase call, made after the last one ended: one that does not answer in time fails, and
     * goes on in a job of its own.
     */
    private suspend fun <T> firebase(call: suspend () -> T): T {
        lastEnded()
        val answer = CompletableDeferred<T>()
        // Whatever the call throws, a cancellation too, is its answer and never ends the scope.
        val running = scope.launch { answer.completeWith(runCatching { call() }) }
        last = running
        return bounded {
            running.join()
            answer.await()
        }
    }

    private suspend fun lastEnded() = bounded { last?.join() }

    private suspend fun <T> bounded(wait: suspend () -> T): T = try {
        withTimeout(firebaseTimeoutMs) { wait() }
    } catch (e: TimeoutCancellationException) {
        throw FirebaseTimeout()
    }

    /** A Firebase call ran out of time. */
    class FirebaseTimeout : Exception("Firebase did not answer in time")

    private suspend fun give(token: String) {
        calls.setToken(token)
        // Only now is a clear still marked moot: the facade holds the token given anew.
        if (prefs.clearPending()) prefs.setClearPending(false)
        given = true
        log("push token given")
    }

    private suspend fun clear() {
        given = false
        prefs.setClearPending(true)
        try {
            calls.clearToken()
        } finally {
            // Also when the facade's clear failed: the delete at Firebase is what makes it stick.
            deleteAtFirebase()
            // A process ending between the two writes clears once more.
            prefs.setMayHoldToken(false)
            prefs.setClearPending(false)
            log("push token cleared")
        }
    }

    companion object {
        /** How long one Firebase call is waited for before it counts as failed. */
        const val FIREBASE_TIMEOUT_MS = 30_000L
    }
}

/** What the accounts' phases say to [PushTokens]. */
object PushAccounts {
    /** Whether an account in [phase] is signed in; null while its stored token is still being read. */
    fun signedIn(phase: AccountPhase): Boolean? = when (phase) {
        AccountPhase.Restoring, AccountPhase.WaitingForSecrets -> null
        else -> KeyRules.signedIn(phase)
    }

    /**
     * Whether any of the accounts is signed in; null (not known yet) when none is and any of them is
     * still being restored: "not signed in yet" must not delete the token a restored account needs.
     */
    fun signedIn(phases: List<AccountPhase>): Boolean? {
        val each = phases.map(::signedIn)
        return if (true in each) true else if (null in each) null else false
    }

    /**
     * Whether a push token is wanted: the switch [on], the system [allowed] notifications and an
     * account [signedIn]; null (not known yet) only while nothing but the accounts can say.
     */
    inline fun wanted(on: Boolean, allowed: () -> Boolean, signedIn: () -> Boolean?): Boolean? =
        if (!on || !allowed()) false else signedIn()
}

/** A notification's tap: the account, and the room and thread when known. Untrusted until [PushTap.target] checked it. */
data class PushTarget(val accountId: String, val roomId: String?, val threadId: String?) {
    override fun toString(): String = "PushTarget(room=${roomId != null}, thread=${threadId != null})"
}

/**
 * The tap's intent. `MainActivity` is exported (launcher, `rocketchat://`), so its extras are
 * untrusted whoever sent them: each is length-checked, the account must be one of the app's, a
 * thread needs a room; anything else is dropped. The result is used only to navigate.
 */
object PushTap {
    const val ACTION = "io.github.sokolcloud.rustket.action.OPEN_PUSH"
    const val EXTRA_ACCOUNT = "io.github.sokolcloud.rustket.extra.PUSH_ACCOUNT"
    const val EXTRA_ROOM = "io.github.sokolcloud.rustket.extra.PUSH_ROOM"
    const val EXTRA_THREAD = "io.github.sokolcloud.rustket.extra.PUSH_THREAD"

    /** The facade's longest id (`MAX_ID_LEN`, bytes of UTF-8). */
    const val MAX_ID_BYTES = 255

    /** The scheme of a tap's data address ([dataFor]); never a `rocketchat://` link. */
    const val DATA_SCHEME = "rustket-push"

    /**
     * The tap intent's data address for notification [tag]: the SHA-256 of the tag in hex, so that
     * two rooms' intents are never `filterEquals` (never share a pending intent) while the address,
     * which Android's activity-start log prints, names neither the account nor the room. Not read
     * back: the extras say what to open.
     */
    fun dataFor(tag: String): String =
        "$DATA_SCHEME:" + java.security.MessageDigest.getInstance("SHA-256").digest(tag.toByteArray(Charsets.UTF_8))
            .joinToString("") { "%02x".format(it) }

    /**
     * Whether an intent with [action] and [flags] opens what its extras say: not a restored
     * activity's old intent ([restored]) and not one replayed from Recents
     * ([LinkGate.FLAG_FROM_HISTORY]), as for a link ([LinkGate.linkToHandle]).
     */
    fun toOpen(action: String?, flags: Int, restored: Boolean): Boolean =
        action == ACTION && !restored && flags and LinkGate.FLAG_FROM_HISTORY == 0

    /** [value] as an id: not empty, at most [MAX_ID_BYTES] bytes, no control characters. */
    fun id(value: String?): String? {
        if (value.isNullOrEmpty() || value.length > MAX_ID_BYTES) return null
        if (value.toByteArray(Charsets.UTF_8).size > MAX_ID_BYTES) return null
        return value.takeIf { v -> v.none { it.isISOControl() } }
    }

    /** What the tap opens, or null when [action] is not the app's or the account is not one of [accounts]. */
    fun target(action: String?, account: String?, room: String?, thread: String?, accounts: Collection<String>): PushTarget? {
        if (action != ACTION) return null
        val a = id(account)?.takeIf { it in accounts } ?: return null
        val r = id(room)
        return PushTarget(a, r, r?.let { id(thread) })
    }
}

/** A notification's text: the push's own (shown as plain text) or one of the app's. */
sealed interface PushText {
    class Plain(val text: String) : PushText {
        override fun toString(): String = "Plain"
    }

    class Localized(val text: LocalizedText) : PushText {
        override fun toString(): String = "Localized(${text.key})"
    }
}

enum class PushChannel(val id: String, val nameKey: String) {
    /** Room messages: high importance. */
    MESSAGES("messages", "mobile.push.channel_messages"),

    /** Plain notes (the server's test push): default importance. */
    OTHER("other", "mobile.push.channel_other"),
}

/** One line of a notification. */
class PushLine(
    val text: String,
    /** When its message was sent (wall clock, ms). */
    val at: Long,
    /** Its message, when known: it has one line only. */
    val id: String?,
    val by: LineBy = LineBy.OTHERS,
) {
    override fun toString(): String = "PushLine"
}

/**
 * What was posted a moment ago, by tag: the system lists it only a little later, and until then it counts as
 * listed ([of]). Any thread.
 */
class JustPosted<T : Any>(private val clock: () -> Long) {
    private val posted = HashMap<String, Pair<T, Long>>()

    @Synchronized
    fun put(tag: String, what: T) {
        posted.values.removeAll { clock() - it.second > LAG_MS }
        posted[tag] = what to clock()
    }

    @Synchronized
    fun drop(tag: String) {
        posted -= tag
    }

    /** What stands under [tag], where the system lists [listed]. */
    @Synchronized
    fun of(tag: String, listed: T?): T? = posted[tag]?.takeIf { clock() - it.second <= LAG_MS }?.first ?: listed

    private companion object {
        const val LAG_MS = 1_000L
    }
}

/** Whose words a line has. */
enum class LineBy {
    OTHERS,

    /** The person's own reply. */
    ME,

    /** The app's: how an action ended. It goes with the next line. */
    APP,
}

/** A notice of the app's own about pushes, not one push's note: at most one of each kind is shown. */
enum class PushNotice(val tag: String, val key: String) {
    /** A push came and could not be read. */
    UNREAD("notice-new-message", "desktop.hidden_body"),

    /** Firebase dropped the pushes it kept for the phone. */
    MISSED("notice-missed", "mobile.push.missed"),
}

/** One notification to show or extend (one per room and one per thread: [tag], id 0). */
class PushShown(
    /** What the push is; null for a [PushNotice]. */
    val kind: PushNoteKind?,
    val channel: PushChannel,
    val tag: String,
    val title: PushText?,
    val line: PushText,
    /** What a tap opens; null: the app as it is. */
    val target: PushTarget?,
    /** When its message was sent ([PushRules.sentAt]). */
    val at: Long,
    /** Now (wall clock, ms), for [PushRules.shownTime]. */
    val now: Long,
    /** [PushLine.id]. */
    val lineId: String?,
    /**
     * When Firebase sent it, by its own clock and as it says, for [ReadElsewhere]. Null where a
     * read room does not prove that it was seen: not known; a call; a thread's reply, whose unread
     * mark goes also when another reply of the thread is deleted (it is in the room's notification
     * only when its thread is not known); a message named by its id alone,
     * which may be such a reply. Never this phone's time.
     */
    val sent: Long? = null,
    /** The buttons its push can have. */
    val act: PushAct? = null,
) {
    /** The same without "Reply". */
    fun withoutReply() = PushShown(kind, channel, tag, title, line, target, at, now, lineId, sent, act?.with(reply = false))

    override fun toString(): String = "PushShown(${kind ?: "notice"})"
}

/** Which pushes become notifications, and how (decision 5 of the push brief). */
object PushRules {
    /** Lines kept in a room's notification. */
    const val MAX_LINES = 8

    /** Characters of an account's name in a title: about half of what a phone shows of it in one line. */
    const val MAX_NAME = 16

    /** The same for an address, which mostly differs from another one in the middle. */
    const val MAX_ADDRESS = 20

    const val PLAIN_TAG = "plain"

    /**
     * How far back a notification's own time may lie: Android 16 drops, without an error, one that
     * is more than 14 days old when it is posted.
     */
    const val MAX_AGE_MS = 13L * 24 * 3_600_000

    /**
     * The tag of a room's notification, or of one of its thread's ([threadId]): of its own, so
     * that what a tap opens is that of every line it shows.
     */
    fun tag(accountId: String, roomId: String?, threadId: String? = null): String =
        "$accountId|${roomId.orEmpty()}" + threadId?.let { "|$it" }.orEmpty()

    /**
     * [note] as a notification, or null: no note, notifications [on] off, or a room message
     * ([PushNoteKind.MESSAGE], [PushNoteKind.ID_ONLY]) while the app is in the [foreground] (it
     * shows unread itself). [several]: more than one account can get pushes, so a title begins with
     * its account's name ([named]); a thread's title begins with the word for one. [at] is when it was sent ([sentAt]), [sent] the same as
     * Firebase says it (null: it does not).
     */
    fun decide(note: PushNote?, foreground: Boolean, on: Boolean, several: Boolean, at: Long, now: Long, sent: Long? = null): PushShown? {
        if (note == null || !on) return null
        val plain = { s: String? -> s?.takeIf { it.isNotBlank() }?.let { PushText.Plain(it) } }
        if (note.kind == PushNoteKind.PLAIN) {
            val title = plain(note.title)
            val body = plain(note.text)
            val line = body ?: title ?: return null
            return PushShown(note.kind, PushChannel.OTHER, PLAIN_TAG, if (body == null) null else title, line, null, at, now, note.messageId)
        }
        if (foreground) return null
        val account = note.accountId ?: return null
        val name = note.accountName
        val target = PushTarget(account, note.roomId, note.roomId?.let { note.threadId })
        val tag = tag(account, note.roomId, target.threadId)
        val titled = { t: String -> if (target.threadId == null) PushText.Plain(t) else PushText.Localized(text("mobile.push.thread_title", "title" to t)) }
        val sentAt = sent.takeIf { note.kind == PushNoteKind.MESSAGE && !note.call && !note.inThread }
        return when (note.kind) {
            PushNoteKind.ID_ONLY -> {
                val n = name ?: return null
                PushShown(note.kind, PushChannel.MESSAGES, tag, titled(n), PushText.Localized(text("desktop.hidden_body")), target, at, now, note.messageId, sentAt, PushAct.of(note, at))
            }
            else -> {
                val title = plain(note.title) ?: plain(note.roomName) ?: plain(note.senderName) ?: name?.let { PushText.Plain(it) }
                val line = plain(note.text)
                    ?: PushText.Localized(text(if (note.encrypted) "desktop.encrypted_body" else "desktop.hidden_body"))
                val shown = if (several && title != null && name != null) named(name, title.text) else title?.text
                PushShown(note.kind, PushChannel.MESSAGES, tag, shown?.let(titled), line, target, at, now, note.messageId, sentAt, PushAct.of(note, at))
            }
        }
    }

    /**
     * [title] with its account's [name] in front, unless it is that name. In the title: a
     * conversation shows its sub text nowhere (Android 14). In front: Android cuts a title at its
     * end, and what stands there is chosen by the server's members.
     */
    private fun named(name: String, title: String): String = if (title == name) title else "${shortName(name)} · $title"

    /**
     * An account's name for a title, a long one cut in the middle to [MAX_NAME] characters (names
     * that differ only at an end stay apart); an address comes without its scheme and keeps more of
     * its front ([MAX_ADDRESS]: a server and its test server).
     */
    private fun shortName(name: String): String {
        val address = name.removePrefix("https://").removePrefix("http://").trimEnd('/')
        val n = address.ifEmpty { name }
        val max = if (name.startsWith("https://") || name.startsWith("http://")) MAX_ADDRESS else MAX_NAME
        val count = n.codePointCount(0, n.length)
        if (count <= max) return n
        val tail = (MAX_NAME - 1) / 2
        val head = n.substring(0, n.offsetByCodePoints(0, max - 1 - tail)).trimEnd()
        return head + "…" + n.substring(n.offsetByCodePoints(n.length, -tail)).trimStart()
    }

    /**
     * [notice] as a notification that opens the app as it is, or null: notifications [on] off, the
     * terms of use pending or the app closed ([held]), or the app in the [foreground]. A second one of a kind changes nothing
     * while the first is shown (its line's id is the tag).
     */
    fun notice(notice: PushNotice, foreground: Boolean, on: Boolean, held: Boolean, at: Long, now: Long): PushShown? {
        if (!on || held || foreground) return null
        return PushShown(null, PushChannel.MESSAGES, notice.tag, null, PushText.Localized(text(notice.key)), null, at, now, notice.tag)
    }

    /** When a push was sent, by Firebase's [sentMs]; [nowMs] when that is not known (0) or in the future. */
    fun sentAt(sentMs: Long, nowMs: Long): Long = if (sentMs in 1..nowMs) sentMs else nowMs

    /**
     * The lines of a room's notification: those it showed and [new] by their time (a push may come
     * after a later one), the last [MAX_LINES]. Null when [new]'s message has its line already (the same push delivered twice): nothing to show.
     */
    fun lines(previous: List<PushLine>, new: PushLine): List<PushLine>? =
        if (new.id != null && previous.any { it.id == new.id }) null else (previous.filter { it.by != LineBy.APP } + new).sortedBy { it.at }.takeLast(MAX_LINES)

    /** The title of a notification that is not shown any more, as far as its buttons name it. */
    fun titleOf(act: PushAct): PushText? {
        val name = act.roomName ?: act.sender ?: return null
        return if (act.threadId == null) PushText.Plain(name) else PushText.Localized(text("mobile.push.thread_title", "title" to name))
    }

    /** The lines once an action ended with [line], which comes last, whatever the clocks say. */
    fun answered(previous: List<PushLine>, line: PushLine): List<PushLine> {
        val stay = previous.filter { it.by != LineBy.APP }
        val at = maxOf(line.at, stay.maxOfOrNull { it.at } ?: line.at)
        return (stay + PushLine(line.text, at, line.id, line.by)).takeLast(MAX_LINES)
    }

    /**
     * When the newest push of a notification was sent, once one sent at [sent] joins it: [before]
     * is that of the notification [shown] already. Null once one of its pushes has no known time.
     */
    fun newest(shown: Boolean, before: Long?, sent: Long?): Long? = when {
        sent == null -> null
        !shown -> sent
        else -> before?.let { maxOf(it, sent) }
    }

    /** The time of a notification with [lines]: its newest line's, at most [MAX_AGE_MS] before [now]. */
    fun shownTime(lines: List<PushLine>, now: Long): Long = maxOf(lines.maxOf { it.at }, now - MAX_AGE_MS)
}

/**
 * Which notifications go (decision 5): the room on screen in the foreground cancels its own and
 * its threads', the thread on screen (its room is not then) its own alone, an
 * account's sign-out (or removal) cancels the account's, the app coming to the foreground cancels its
 * own notices, switching notifications off cancels all, and a room read elsewhere cancels its own
 * ([ReadElsewhere]).
 */
class PushCancels(
    private val shelf: NotificationShelf,
    /** Monotonic milliseconds. */
    private val clock: () -> Long = { System.nanoTime() / 1_000_000 },
) {
    /** What a notification holds ([newest], as [PushRules.newest]) and when it was last posted. */
    private class Posted(val newest: Long?, val at: Long)

    /**
     * The newest push of each notification this process showed. Android takes a notification a
     * moment after the call that posts it: until then the shelf still gives the one before.
     */
    private val posted = HashMap<String, Posted>()

    /** What happens to a notification while one of its actions runs: its cancel waits for the action's last post. */
    private class Acting {
        var actions = 0
        var gone = false
        var shown = false
    }

    private val acting = HashMap<String, Acting>()

    /** An action of [tag] begins; [acted] ends it. */
    @Synchronized
    fun acting(tag: String) {
        acting.getOrPut(tag, ::Acting).actions++
    }

    /** The notification [tag] goes once its action ended. */
    @Synchronized
    fun gone(tag: String) {
        acting[tag]?.gone = true
    }

    /**
     * An action of [tag] ended with [result], a line shown by [post]. The notification goes when the
     * action says so and nothing was added to it meanwhile, or when it was to go before; after the line all the same: only a
     * post ends the system's wait for a reply.
     */
    @Synchronized
    fun acted(tag: String, result: ActionResult, post: (ActionResult.Line) -> Unit) {
        val a = acting[tag] ?: return
        a.actions--
        if (result is ActionResult.Line) post(result) else if (!a.shown) a.gone = true
        if (a.actions > 0) return
        acting -= tag
        if (a.gone) cancel(tag)
    }

    /**
     * Shows [shown] by [post]; one at a time with [readElsewhere] and the cancelling of a room:
     * what is shown while one of them runs is shown after it.
     */
    @Synchronized
    fun show(shown: PushShown, post: (PushShown) -> Unit) {
        // One the person took away holds nothing any more; one posted a moment ago may not be listed yet.
        val gone = posted[shown.tag]?.let { clock() - it.at > LISTED_MS } == true && shown.tag !in shelf.activeTags()
        if (gone) posted -= shown.tag
        val before = posted[shown.tag]
        posted[shown.tag] = Posted(PushRules.newest(before != null, before?.newest, shown.sent), clock())
        acting[shown.tag]?.let {
            it.shown = true
            it.gone = false
        }
        post(shown)
    }

    @Synchronized
    private fun cancel(tag: String) {
        acting[tag]?.let {
            it.gone = true
            return
        }
        posted -= tag
        shelf.cancel(tag)
    }

    /** The room's notification and those of its threads. */
    @Synchronized
    fun room(accountId: String, roomId: String) {
        val tag = PushRules.tag(accountId, roomId)
        cancel(tag)
        known().filter { it.startsWith("$tag|") }.forEach(::cancel)
    }

    fun thread(accountId: String, roomId: String, threadId: String) = cancel(PushRules.tag(accountId, roomId, threadId))

    @Synchronized
    fun account(accountId: String) = ofAccount(accountId, known()).forEach(::cancel)

    // Not `cancel`: called on the main thread, which waits for no notification being shown.
    fun notices() = PushNotice.entries.forEach { shelf.cancel(it.tag) }

    @Synchronized
    fun all() = known().forEach(::cancel)

    /** The tags shown, those posted a moment ago and not listed yet included. */
    private fun known(): Set<String> = shelf.activeTags().toSet() + posted.keys

    /**
     * The rooms [readUpTo] ([ReadElsewhere.readUpTo]) of an account: their notifications whose every
     * message was read go. A thread's stays: no room has its tag.
     */
    @Synchronized
    fun readElsewhere(accountId: String, readUpTo: Map<String, Long>) {
        val newest = shelf.newest()
        for (tag in ofAccount(accountId, newest.keys)) {
            val until = readUpTo[tag.removePrefix(PushRules.tag(accountId, null))]
            val asPosted = posted[tag].let { it == null || ReadElsewhere.goes(it.newest, until) }
            if (asPosted && ReadElsewhere.goes(newest[tag], until)) cancel(tag)
        }
    }

    private fun ofAccount(accountId: String, tags: Collection<String>): List<String> {
        val prefix = PushRules.tag(accountId, null)
        return tags.filter { it.startsWith(prefix) }
    }

    companion object {
        /** Android lists a notification long before that. */
        const val LISTED_MS = 10_000L
    }
}

/** An account's line in the settings' "Notifications": its name and what its push state means. */
class PushAccountLine(val serverId: String, val name: String, val state: LocalizedText, val gatewayNote: LocalizedText?) {
    override fun toString(): String = "PushAccountLine(${state.key}, gateway=${gatewayNote != null})"
}

/** The settings' "Notifications" section (decision 8). */
class PushSection(
    /** The switch can be used (the build can receive notifications). */
    val switchEnabled: Boolean,
    val on: Boolean,
    /** "This build cannot receive notifications." */
    val notInBuild: LocalizedText?,
    /** "Notifications are blocked…", with the button to the system's settings of the app. */
    val blocked: LocalizedText?,
    val accounts: List<PushAccountLine>,
)

/** One signed-in account as the section needs it. */
class PushAccount(val serverId: String, val name: String, val push: PushState)

object PushSettingsRules {
    fun stateText(status: PushStatus): LocalizedText = text(
        when (status) {
            PushStatus.REGISTERED -> "mobile.push.state_registered"
            PushStatus.WAITING -> "mobile.push.state_waiting"
            PushStatus.FAILED -> "mobile.push.state_failed"
            PushStatus.SERVER_OFF -> "mobile.push.state_server_off"
            PushStatus.OFFICIAL_GATEWAY -> "mobile.push.official_gateway"
            PushStatus.NO_TOKEN -> "mobile.push.state_no_token"
        },
    )

    fun section(configured: Boolean, on: Boolean, allowed: Boolean, accounts: List<PushAccount>): PushSection = PushSection(
        switchEnabled = configured,
        on = on,
        notInBuild = if (configured) null else text("mobile.push.not_in_build"),
        blocked = if (configured && on && !allowed) text("mobile.push.blocked") else null,
        accounts = if (!configured) {
            emptyList()
        } else {
            accounts.map { a ->
                PushAccountLine(
                    a.serverId,
                    a.name,
                    stateText(a.push.status),
                    // The state's own words say it already with OFFICIAL_GATEWAY.
                    if (a.push.officialGateway == true && a.push.status != PushStatus.OFFICIAL_GATEWAY) text("mobile.push.official_gateway") else null,
                )
            }
        },
    )
}

/** When the app asks for the notification permission (decision 4). */
object PermissionRules {
    /** The person turned the switch on. */
    fun askOnSwitchOn(on: Boolean, mayAsk: Boolean): Boolean = on && mayAsk

    /** An account signed in while the switch is on and the app never asked; not over the terms of use. */
    fun askAfterSignIn(on: Boolean, mayAsk: Boolean, asked: Boolean, termsPending: Boolean = false): Boolean =
        on && mayAsk && !asked && !termsPending
}
