package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LinkTarget
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.MessagePlace
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.Reveal
import io.github.sokolcloud.rustket.ffi.RoomTarget
import io.github.sokolcloud.rustket.ffi.TimelineSnapshot
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch

/** What a screen does once `Room.reveal` ended ([ShowRules.after]). */
sealed interface ShowStep {
    /** `Shown`: the list goes to the row once and marks it. */
    data object Scroll : ShowStep

    /** A short notice with [text]; [retry]: it offers the same reveal again. */
    data class Tell(val text: LocalizedText, val retry: Boolean = false) : ShowStep

    /** Nothing: replaced by a newer request, the room left, the app in the background. */
    data object Quiet : ShowStep
}

/** The account's suspension as a reveal needs it: the core answers `NotConnected` until the app's return ended it. */
interface Suspension {
    /** As the core says now. */
    fun lasts(): Boolean

    /** Returns once it is over; at once without one. */
    suspend fun ended()

    companion object {
        val NONE = object : Suspension {
            override fun lasts() = false

            override suspend fun ended() = Unit
        }
    }
}

object ShowRules {
    /**
     * How long a message asked for during a suspension is waited for: a suspension that still runs
     * when the app is back (about three seconds at most) and the resume after it, not a person who
     * is away.
     */
    const val SUSPENDED_WAIT_MS = 15_000L

    /** How a `reveal` ended: its answer, or its error. */
    sealed interface Outcome {
        data class Answer(val reveal: Reveal) : Outcome

        data class Failed(val error: ErrorInfo) : Outcome
    }

    /**
     * What follows [outcome]: nothing is scrolled to or marked before the facade said `Shown`;
     * `NotLoaded` and `Gone` have their sentences; `Cancelled` (a newer request), `UnknownRoom`
     * (the handle or its room ended: its closing says why) and `NotConnected` (the app went to
     * the background and stayed there, [SUSPENDED_WAIT_MS]) say nothing; any other error its own sentence (a page's error as
     * for loading older messages), with Retry for the network's, a time-out's and the server's.
     * [ofThread]: a reply looked for in the room since threads are switched off; the room has it
     * only if it was sent there too, so `NotLoaded` then says that they are off.
     */
    fun after(outcome: Outcome, ofThread: Boolean = false): ShowStep = when (outcome) {
        is Outcome.Answer -> when (outcome.reveal) {
            Reveal.SHOWN -> ShowStep.Scroll
            Reveal.NOT_LOADED -> ShowStep.Tell(text(if (ofThread) "mobile.refusal.threads_off" else "room_timeline.jump_not_loaded"))
            Reveal.GONE -> ShowStep.Tell(text("mobile.show.gone"))
        }
        is Outcome.Failed -> when (outcome.error.kind) {
            ErrorKind.Cancelled, ErrorKind.UnknownRoom, ErrorKind.NotConnected -> ShowStep.Quiet
            // A failure a second try may pass: the notice offers Retry.
            ErrorKind.Network, ErrorKind.Timeout, ErrorKind.Server -> ShowStep.Tell(ErrorText.room(outcome.error), retry = true)
            else -> ShowStep.Tell(ErrorText.room(outcome.error))
        }
    }
}

/** Where the list puts a message it was asked to show ([ScrollTarget.Row.newViewing]: a reveal, a thread's reply). */
object RevealPlace {
    /**
     * How much of the list (laid out from the bottom, [viewport] pixels high) stays above the row
     * shown ([rowSize] pixels), so that what precedes it is in view: about a quarter of the
     * list, less when the row would not fit under that, none for a row taller than the list.
     */
    fun gapAbove(viewport: Int, rowSize: Int): Int = minOf(viewport / 4, maxOf(0, viewport - rowSize))

    /**
     * Where the top of the row shown goes, in pixels below the list's top ([viewport] high): the
     * gap above it ([gapAbove]), which shrinks as far as needed to show the row's whole height
     * ([rowSize]), to none for a row as tall as the list or taller, so that the row's start is
     * always on screen. The unread divider right above the row ([dividerSize], 0 without one)
     * is part of that gap: it is drawn in it whole when the row still fits under it, never below
     * the row's start.
     */
    fun rowTop(viewport: Int, rowSize: Int, dividerSize: Int): Int =
        maxOf(0, minOf(maxOf(viewport / 4, dividerSize), viewport - rowSize))

    /**
     * How far the list scrolls (in the direction of older rows) to bring a row whose top is
     * [currentTop] pixels below the list's top to [rowTop]: negative moves it up.
     */
    fun scroll(viewport: Int, currentTop: Int, rowSize: Int, dividerSize: Int): Int = rowTop(viewport, rowSize, dividerSize) - currentTop
}

/**
 * When the top of a room's list offers "Load older messages": the facade may answer
 * `load_older` `true` with nothing older shown (it stops a long run of pages that show nothing:
 * hidden thread replies, hidden system messages), and the automatic trigger asks only once per
 * oldest row ([PagingTrigger]), so a room whose newest messages are all hidden would stay empty.
 */
object LoadMoreRules {
    /** Where the timeline is: its epoch and its two oldest rows the server has ([oldestSentIds]). */
    fun place(snapshot: TimelineSnapshot): String = "${snapshot.epoch}:${snapshot.oldestSentIds.joinToString(",")}"

    /**
     * After a `load_older` that answered `true` ([before]: the timeline when it was asked,
     * [after]: when it answered): the place where nothing older came while older messages remain,
     * or null when the page moved the oldest rows (or a new timeline came, or the start).
     */
    fun stalled(before: TimelineSnapshot?, after: TimelineSnapshot?): String? {
        if (before == null || after == null || !after.hasMoreBefore) return null
        if (before.epoch != after.epoch) return null
        val place = place(after)
        return place.takeIf { it == place(before) }
    }

    /**
     * Whether the top of [snapshot] offers "Load older messages": older messages remain, no page
     * loads or failed (the failure has its own Retry), and the last `true` left the timeline at
     * this place ([stalled]).
     */
    fun offer(snapshot: TimelineSnapshot?, stalled: String?): Boolean =
        snapshot != null && stalled != null && snapshot.hasMoreBefore && !snapshot.loadingBefore &&
            snapshot.historyError == null && place(snapshot) == stalled

    /**
     * Whether the Up key on the oldest message loaded asks for older ones and stays there: while
     * they remain, also while they load. Not where the top holds a button to go up to ("Retry", or
     * the [offer]), nor at the start.
     */
    fun upAsks(snapshot: TimelineSnapshot?, stalled: String?): Boolean =
        snapshot != null && snapshot.hasMoreBefore && snapshot.historyError == null && !offer(snapshot, stalled)
}

/** The room a message to show is in ([ShowChain]). */
sealed interface ShowRoom {
    /** A room by its id (the room on screen, a search's room); [title] its name for "Opening…" when known. */
    data class Id(val room: OpenRoom, val title: String = "") : ShowRoom {
        // A room's name is never written out.
        override fun toString(): String = "Id(room=$room)"
    }

    /** A link's room as the facade named it ([LinkTarget.target]). */
    data class Target(val serverId: String, val target: AppTarget) : ShowRoom
}

/** The steps of [ShowChain] ([AppCore] carries them out; tests fake them). */
interface ShowSteps {
    /** The room on screen now (alone, or under a thread or the thread list), null when none. */
    fun onScreen(): OpenRoom?

    /**
     * Opens [target] of [serverId] over the room on screen (its screen gives way to "Opening…",
     * Back returns to it) and waits until its room's screen is there: that room; null when it
     * could not be opened (the "Opening…" screen says why and stays) or the user went elsewhere.
     */
    suspend fun open(serverId: String, target: AppTarget, title: String = ""): OpenRoom?

    /** `Room.locate` on [room]'s handle; throws the facade's error. Ends when [room] leaves the screen. */
    suspend fun locate(room: OpenRoom, messageId: String): MessagePlace

    /**
     * Shows [messageId] at [tsMs] on [room]'s screen ([threadId] null: closing a thread or the
     * thread list over it) or on the screen of its thread [threadId], opened over the room when
     * it is not on screen; with threads switched off on the server as with [threadId] null. Ends
     * when [room] leaves the screen.
     */
    suspend fun reveal(room: OpenRoom, threadId: String?, messageId: String, tsMs: Long?)

    fun post(text: LocalizedText)
}

/**
 * Shows a message where it lives (the guide's steps): its room opened when it is not the one on
 * screen, `locate` asked when its place (thread and time) is not known, then `reveal` in its
 * thread (opened over the room: Back returns to the room) or in the room. A step's failure ends
 * the chain with its sentence and leaves the user on the last screen that opened. The app looks
 * into no address: what is a message's link, where a message lives and whether it is shown are
 * the facade's answers.
 */
class ShowChain(private val steps: ShowSteps, private val log: (String) -> Unit) {
    /**
     * [place]: what is known (a search hit's thread and time); null asks `locate`. [quote]: the
     * message of a quote, which may be another room's ([ShowText.locate]).
     */
    suspend fun run(where: ShowRoom, messageId: String, place: MessagePlace? = null, quote: Boolean = false) {
        val room = room(where) ?: return
        val at = place ?: try {
            steps.locate(room, messageId)
        } catch (e: CancellationException) {
            throw e
        } catch (e: FfiException) {
            log("show: locate ended: ${e.javaClass.simpleName}")
            ShowText.locate(ErrorText.info(e), quote)?.let(steps::post)
            return
        }
        // The user went elsewhere meanwhile: nothing more.
        if (steps.onScreen() != room) return
        steps.reveal(room, at.threadId, messageId, at.tsMs)
    }

    /**
     * A tap on a quote of a row of [room] ([quotedId]: the quoted message): [target] (`Room.quote_target`
     * on the handle that shows the row) says first where the message lives when that is not this
     * room; with an answer it is shown as a tapped link's message (the room opened over the one on
     * screen), without one in this room ([ShowText.locate]'s quote sentence when it is not there).
     */
    suspend fun quote(room: OpenRoom, quotedId: String, target: suspend () -> LinkTarget?) {
        val found = try {
            target()
        } catch (e: CancellationException) {
            throw e
        } catch (e: FfiException) {
            log("show: quote target failed: ${e.javaClass.simpleName}")
            null
        }
        if (found != null) {
            run(ShowRoom.Target(room.serverId, found.target.app()), found.messageId)
        } else {
            run(ShowRoom.Id(room), quotedId, quote = true)
        }
    }

    /** The room of [where] on screen: the one there already, or opened over it. */
    private suspend fun room(where: ShowRoom): OpenRoom? {
        val here = steps.onScreen()
        return when (where) {
            is ShowRoom.Id -> if (here == where.room) here else steps.open(where.room.serverId, AppTarget.Room(where.room.rid), where.title)
            is ShowRoom.Target -> {
                val rid = (where.target as? AppTarget.Room)?.rid
                if (here != null && rid != null && here == OpenRoom(where.serverId, rid)) here else steps.open(where.serverId, where.target)
            }
        }
    }
}

/** The sentences of showing a message. */
object ShowText {
    /**
     * `locate`'s failure: `MessageGone` (missing, removed, of another room, not readable) "The
     * message was not found…", for a [quote] "This message is in another conversation or was
     * deleted" (a quote of another room's message is common, and the facade does not name its
     * room yet); `Cancelled` and `UnknownRoom` (the room left or ended) nothing; the rest as a
     * room's errors.
     */
    fun locate(error: ErrorInfo, quote: Boolean = false): LocalizedText? {
        val kind = error.kind
        return when {
            kind is ErrorKind.Refused && kind.refusal == Refusal.MESSAGE_GONE ->
                text(if (quote) "mobile.show.quote_not_found" else "mobile.show.not_found")
            kind == ErrorKind.Cancelled || kind == ErrorKind.UnknownRoom -> null
            else -> ErrorText.room(error)
        }
    }
}

/** [RoomTarget] as the app's [AppTarget]. */
fun RoomTarget.app(): AppTarget = when (this) {
    is RoomTarget.Room -> AppTarget.Room(rid)
    is RoomTarget.Name -> AppTarget.Name(name)
    is RoomTarget.User -> AppTarget.User(username)
    is RoomTarget.Users -> AppTarget.Users(usernames)
}

/**
 * A tap on a link of a message (its body, a thread's, an attachment's text): the facade says
 * first whether it is a link to a message of the account's server (`Account.link_target`); with
 * an answer the message is shown in the app ([show]: [ShowChain]), otherwise the link goes to
 * the browser as before. A second tap on the same link while its first one is still being
 * answered (the target, the room, `locate`) starts nothing. The link is kept only while that
 * runs, never logged or saved.
 */
class LinkTaps(
    private val scope: CoroutineScope,
    /** `Account.link_target` of account [serverId]; null: not a message's link (or no account). */
    private val target: suspend (serverId: String, url: String) -> LinkTarget?,
    /** Runs the chain for [LinkTarget] (returns once its last step was asked, or it ended). */
    private val show: suspend (serverId: String, target: LinkTarget) -> Unit,
    private val log: (String) -> Unit,
) {
    private val busy = HashSet<Pair<String, String>>()

    /**
     * The link [url] of account [serverId] was tapped: [browser] opens it there when it is not a
     * message's link. Null when the tap started nothing (a link the app does not open, or the same
     * link still being answered).
     */
    fun tap(serverId: String, url: String, browser: () -> Unit): Job? {
        if (!LinkRules.opens(url)) return null
        val key = serverId to url
        if (!synchronized(busy) { busy.add(key) }) return null
        val job = scope.launch {
            val found = try {
                target(serverId, url)
            } catch (e: CancellationException) {
                throw e
            } catch (e: FfiException) {
                log("link target failed: ${e.javaClass.simpleName}")
                null
            }
            if (found == null) browser() else show(serverId, found)
        }
        job.invokeOnCompletion { synchronized(busy) { busy.remove(key) } }
        return job
    }
}
