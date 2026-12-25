package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.Account
import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.SendAvailability
import io.github.sokolcloud.rustket.ffi.VideoCallAgain
import io.github.sokolcloud.rustket.ffi.VideoCallCard
import io.github.sokolcloud.rustket.ffi.VideoCallFace
import io.github.sokolcloud.rustket.ffi.VideoCallLink
import io.github.sokolcloud.rustket.ffi.VideoCallOffer
import io.github.sokolcloud.rustket.ffi.VideoCallOptions
import io.github.sokolcloud.rustket.ffi.VideoCallState
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch

// Video calls: docs/mobile.md, "Video calls"; mobile/android/README.md, "Video calls".

/** The facade's video-call calls of one account; tests answer them. */
interface CallCalls {
    suspend fun options(rid: String): VideoCallOptions

    /** Starts a call in room [rid] and answers its id. */
    suspend fun start(rid: String): String

    /** The answer holds an address made for this user: never print it. */
    suspend fun join(callId: String, mic: Boolean, cam: Boolean): VideoCallLink

    companion object {
        fun of(account: Account): CallCalls = object : CallCalls {
            override suspend fun options(rid: String) = account.videoCallOptions(rid)

            override suspend fun start(rid: String) = account.startVideoCall(rid)

            override suspend fun join(callId: String, mic: Boolean, cam: Boolean) = account.joinVideoCall(callId, mic, cam)
        }
    }
}

/** A tap that asked for a call: [no] grows with each one in the app, [at]: when ([AppCore.clock]). */
class CallTap(val no: Long, val at: Long)

/**
 * The taps that count, in all accounts: the call of the [newest] one opens. A tap counts until it
 * ended without its call being opened ([forget]); one whose call was opened stays, so that no
 * older call opens over it. [clock]: [AppCore.clock]. Its lock is a leaf.
 */
class CallTaps(private val clock: () -> Long) {
    private var last = 0L
    private val counting = ArrayList<CallTap>()

    @Synchronized
    fun tap(): CallTap = CallTap(++last, clock()).also { counting += it }

    @Synchronized
    fun forget(tap: CallTap) {
        counting -= tap
    }

    @Synchronized
    fun newest(tap: CallTap): Boolean = counting.lastOrNull() === tap
}

/**
 * A joined call's address on its way to the browser or the call's app. Whoever holds the address
 * may be let into the call as the user: in memory only, never logged, shown, saved or put into a
 * notice ([toString] leaves it out; no data class). [room]: for the notices; [started]: the join
 * followed a start of ours; [tap]: the one it belongs to.
 */
class CallOpen(val room: OpenRoom, val url: String, val embedded: Boolean, val started: Boolean, val tap: CallTap) {
    override fun toString(): String = "CallOpen(embedded=$embedded, started=$started)"
}

/** A card's button. */
enum class CallButton { JOIN, AGAIN, BACK }

/**
 * A call's card as it is drawn ([CallRules.card]): the head ([title], [second] line, the icon
 * crossed out when [off]) and, with a [button], the footer with it and the [faces]. [busy]: the
 * address of a tapped Join is on its way.
 */
data class CardModel(
    val title: LocalizedText,
    val second: LocalizedText? = null,
    val off: Boolean = false,
    val button: CallButton? = null,
    val busy: Boolean = false,
    val faces: List<VideoCallFace> = emptyList(),
)

/** The "Video call" entry of a room's details: disabled with its [reason] while the room takes none. */
data class CallEntry(val enabled: Boolean, val reason: LocalizedText?)

/** Why the sheet cannot start a call, in place of its switches; [retry]: asking again may help. */
data class CallProblem(val title: LocalizedText?, val body: LocalizedText, val retry: Boolean)

/** How a start that failed is shown in its sheet: a [Problem] in place of the switches, or a [Said] line under them. */
sealed interface StartEnd {
    data class Problem(val problem: CallProblem) : StartEnd

    data class Said(val text: LocalizedText) : StartEnd
}

/** The sheet's buttons, in order. */
enum class SheetButton { CANCEL, START, RETRY, CLOSE }

/**
 * The start sheet as it is drawn ([CallRules.sheet]); [mic] and [cam]: the switch as it stands,
 * null where the provider has none; [progress]: what runs.
 */
data class SheetModel(
    val hint: LocalizedText?,
    val embedded: LocalizedText?,
    val mic: Boolean?,
    val cam: Boolean?,
    val problem: CallProblem?,
    val progress: LocalizedText?,
    val said: LocalizedText?,
    val buttons: List<SheetButton>,
    val canStart: Boolean,
)

object CallRules {
    /** So long after its tap an address is not opened: a call must not begin when the person comes back to the app much later. */
    const val OPEN_MS = 60_000L

    /** The same after "Start call": a start and its join, one after the other, in front of a waiting person. */
    const val START_OPEN_MS = 120_000L

    /** How long Join stays busy after its address was handed over: until the browser covers the app. */
    const val HANDED_MS = 3_000L

    /** Above this font scale a card's title has two lines. */
    const val TWO_LINES_FROM = 1.3f

    /** A Join on a card: the microphone on, the camera off, as the server's own card. */
    const val CARD_MIC = true
    const val CARD_CAM = false

    // The card

    /** The card of [call]; [joining]: its Join runs; [online]: the account is connected ([StatusText.online]). */
    fun card(call: VideoCallCard, joining: Boolean, online: Boolean): CardModel {
        val join = CallButton.JOIN.takeIf { call.canJoin }
        val busy = join != null && joining
        return when (val state = call.state) {
            // Without a connection it can last: no promise of loading.
            VideoCallState.Loading -> CardModel(text(if (online) "videoconf.loading" else "videoconf.call"))
            VideoCallState.Unavailable -> CardModel(text("mobile.call.unavailable"), off = true)
            VideoCallState.Calling ->
                if (join != null) {
                    CardModel(text("videoconf.incoming_title"), button = join, busy = busy)
                } else {
                    CardModel(text("videoconf.calling"), text("videoconf.waiting"))
                }
            VideoCallState.Ongoing ->
                CardModel(text("videoconf.ongoing"), joined(call), button = join, busy = busy, faces = if (join != null) call.faces else emptyList())
            is VideoCallState.Ended -> {
                val again = call.again?.let(::again)
                val second = when {
                    state.notAnswered -> text("videoconf.notice_no_answer")
                    again != null -> null
                    else -> joined(call)
                }
                CardModel(text("videoconf.ended"), second, off = true, button = again)
            }
        }
    }

    private fun again(again: VideoCallAgain): CallButton = when (again) {
        VideoCallAgain.AGAIN -> CallButton.AGAIN
        VideoCallAgain.BACK -> CallButton.BACK
    }

    /** "3 joined"; nothing when the server names nobody. */
    private fun joined(call: VideoCallCard): LocalizedText? =
        if (call.joined == 0u) null else text("videoconf.joined", "count" to call.joined.toLong())

    fun label(button: CallButton): LocalizedText = when (button) {
        CallButton.JOIN -> text("videoconf.join")
        CallButton.AGAIN -> text("videoconf.call_again")
        CallButton.BACK -> text("videoconf.call_back")
    }

    /** The lines a card's title takes, the same in every state. */
    fun titleLines(fontScale: Float): Int = if (fontScale > TWO_LINES_FROM) 2 else 1

    // Where a call can be started

    /** Whether the room's top bar has the button "Video call" (where it has the room: [LayoutRules.callInBar]). */
    fun inBar(offer: VideoCallOffer?): Boolean = when (offer) {
        VideoCallOffer.AVAILABLE -> true
        VideoCallOffer.UNAVAILABLE, null -> false
    }

    /** The entry of the room's details; null without one. [send]: the room's composer, which can say why there is no call. */
    fun entry(offer: VideoCallOffer?, send: SendAvailability): CallEntry? = when (offer) {
        VideoCallOffer.AVAILABLE -> CallEntry(enabled = true, reason = null)
        VideoCallOffer.UNAVAILABLE -> CallEntry(enabled = false, reason = unavailable(send))
        null -> null
    }

    /** Why a room with video calls takes none now: the composer's sentence where it is the reason. */
    fun unavailable(send: SendAvailability): LocalizedText {
        val general = text("videoconf.call_unavailable")
        return when (send) {
            SendAvailability.Archived, SendAvailability.ReadOnly, SendAvailability.YouBlocked, SendAvailability.BlockedByPartner ->
                SendText.blocked(send) ?: general
            SendAvailability.Allowed, SendAvailability.NotJoined, SendAvailability.Muted, is SendAvailability.EncryptionRequired,
            is SendAvailability.AskUnencrypted,
            -> general
        }
    }

    // The sheet

    /** The sheet for [s]. */
    fun sheet(s: CallSheetState): SheetModel {
        val asked = s.asked
        val options = (asked as? CallAsked.Options)?.options
        val problem = (asked as? CallAsked.Failed)?.problem
        return SheetModel(
            // Nothing will be started where only "Close" is left.
            hint = text(if (s.direct) "mobile.call.start_hint_direct" else "mobile.call.start_hint").takeIf { problem == null || problem.retry },
            embedded = text("videoconf.embedded_hint_body").takeIf { options?.embedded == true },
            mic = s.mic.takeIf { options?.mic == true },
            cam = s.cam.takeIf { options?.cam == true },
            problem = problem,
            progress = when {
                s.opening -> text("mobile.call.joining")
                s.busy -> text("mobile.call.starting")
                asked == CallAsked.Asking -> text("admin.loading")
                else -> null
            },
            said = s.said,
            buttons = when {
                problem == null -> listOf(SheetButton.CANCEL, SheetButton.START)
                problem.retry -> listOf(SheetButton.CANCEL, SheetButton.RETRY)
                else -> listOf(SheetButton.CLOSE)
            },
            canStart = canStart(s),
        )
    }

    /** Whether the person may leave the sheet: not before the start was answered; while its call is being joined, yes ([CallsModel.dismiss]). */
    fun canLeave(s: CallSheetState): Boolean = !s.busy || s.opening

    fun canStart(s: CallSheetState): Boolean = s.open && !s.busy && s.asked is CallAsked.Options

    /**
     * Whether "Start call" has waited long enough; in a sheet's first state it waits for nothing. Not while a start
     * runs: it may fail between this and [CallsModel.start], which would then start another one.
     */
    fun waited(s: CallSheetState, gate: ConfirmGate, now: Long): Boolean =
        !s.busy && (s.waits == 0 || gate.acceptEnabled(s.waits.toULong(), now))

    // The errors

    private fun info(error: Throwable): ErrorInfo? = (error as? FfiException)?.let(ErrorText::info)

    /** The reason inside a sentence of a call that failed. */
    private fun why(info: ErrorInfo?): LocalizedText = when (info?.kind) {
        null -> text("mobile.error.internal")
        // Not ErrorText's sentence, which speaks of the sign-in options.
        ErrorKind.NotConnected -> text("mobile.invite.not_connected")
        ErrorKind.Unsupported -> text("mobile.status.unsupported")
        else -> ErrorText.room(info)
    }

    private fun failed(what: String, why: LocalizedText): LocalizedText =
        text("mobile.report.failed_why", "failed" to text(what), "why" to why)

    /** The server has no usable call app, for somebody who wants to start a call; null for any other error. */
    private fun noApp(info: ErrorInfo?): CallProblem? = when ((info?.kind as? ErrorKind.Refused)?.refusal) {
        Refusal.CALLS_NO_PROVIDER ->
            CallProblem(text("videoconf.no_provider_title"), text("videoconf.no_provider_body"), retry = false)
        Refusal.CALLS_NOT_ENABLED ->
            CallProblem(text("videoconf.not_configured_title"), text("videoconf.not_configured_body"), retry = false)
        else -> null
    }

    /** What the sheet shows when the options could not be had. */
    fun optionsFailed(error: Throwable): CallProblem {
        val info = info(error)
        val kind = info?.kind
        return noApp(info) ?: CallProblem(null, why(info), retry = kind !is ErrorKind.Refused && kind != ErrorKind.Unsupported)
    }

    /**
     * What the sheet shows when the start failed. `NotConnected` means that nothing was started;
     * after `Network`, `Timeout`, `Server`, `Internal`, `AccountStopped`, `InvalidArgument` (the
     * room's start runs already), `Refused` with `OTHER` or an error of no known kind the call
     * may exist: the sheet says so, and only the person starts again.
     */
    fun startFailed(error: Throwable): StartEnd {
        val info = info(error)
        noApp(info)?.let { return StartEnd.Problem(it) }
        val kind = info?.kind
        val unsure = when (kind) {
            null, ErrorKind.Network, ErrorKind.Timeout, ErrorKind.Server, ErrorKind.Internal,
            ErrorKind.AccountStopped, ErrorKind.InvalidArgument -> true
            is ErrorKind.Refused -> kind.refusal == Refusal.OTHER
            else -> false
        }
        return StartEnd.Said(
            when {
                unsure -> text("mobile.call.maybe_started")
                kind == ErrorKind.NotConnected -> text("mobile.admin.not_connected")
                else -> failed("videoconf.start_failed", why(info))
            },
        )
    }

    /** [startFailed] as a notice, once the sheet is gone. */
    fun startFailedNotice(error: Throwable): LocalizedText = when (val end = startFailed(error)) {
        is StartEnd.Said -> end.text
        is StartEnd.Problem -> failed("videoconf.start_failed", end.problem.body)
    }

    /** The notice of a card's Join that failed. */
    fun joinFailed(error: Throwable): LocalizedText {
        val info = info(error)
        val kind = info?.kind
        // The bodies about the call apps speak to somebody who starts a call.
        noApp(info)?.title?.let { return it }
        return when {
            kind is ErrorKind.Refused && kind.refusal == Refusal.CALL_OVER -> text("mobile.refusal.call_over")
            kind == ErrorKind.NotConnected -> text("mobile.invite.not_connected")
            else -> failed("videoconf.join_failed", why(info))
        }
    }

    /** The notice when the call was started and its join failed: Join on the card is the advice only where it can help. */
    fun startedNotJoined(error: Throwable): LocalizedText {
        val info = info(error)
        val passing = info != null && (ErrorText.transient(info) || info.kind == ErrorKind.NotConnected)
        return if (passing) text("mobile.call.started_not_joined", "why" to why(info)) else startedFailed(why(info))
    }

    private fun startedFailed(why: LocalizedText): LocalizedText = text("mobile.call.started_failed", "why" to why)

    // Opening

    /** Whether a call's address opens: a web address ([LinkRules.opens], checked again here), nothing else. */
    fun opens(url: String): Boolean = LinkRules.opens(url) && !url.startsWith("mailto:", ignoreCase = true)

    /** The last moment [open] may be opened, counted from its tap. */
    fun until(open: CallOpen): Long = open.tap.at + if (open.started) START_OPEN_MS else OPEN_MS

    /** Whether [open] is too old at [now]. */
    fun expired(open: CallOpen, now: Long): Boolean = now > until(open)

    /** The notice of an address this app does not open. */
    fun refused(open: CallOpen): LocalizedText = notOpened(open, text("videoconf.bad_url"))

    /** The notice when no app takes the address. */
    fun noApp(open: CallOpen): LocalizedText {
        val why = text("mobile.room.no_app_for_link")
        return if (open.started) startedFailed(why) else why
    }

    private fun notOpened(open: CallOpen, why: LocalizedText): LocalizedText =
        if (open.started) startedFailed(why) else failed("videoconf.join_failed", why)
}

/** The microphone and the camera as last chosen in a start sheet: one choice for the app, in memory only. */
class CallChoice {
    @Volatile var mic: Boolean = true

    @Volatile var cam: Boolean = false
}

/** What the start sheet knows of the room's options. */
sealed interface CallAsked {
    data object Asking : CallAsked

    data class Options(val options: VideoCallOptions) : CallAsked

    data class Failed(val problem: CallProblem) : CallAsked
}

/**
 * The start sheet: [room] (null: closed) with its [name] as shown, [direct] a one-to-one
 * conversation; [busy] while its call is being started and, [opening], joined; [said] how the
 * start ended; [waits] how often "Start call" had to wait anew in this sheet ([ConfirmGate]):
 * after a start that failed, and after "Retry", whose place it takes.
 * [over]: the navigation the sheet was opened over (any change closes it).
 */
data class CallSheetState(
    val room: OpenRoom? = null,
    val name: String = "",
    val direct: Boolean = false,
    val asked: CallAsked = CallAsked.Asking,
    val mic: Boolean = true,
    val cam: Boolean = false,
    val busy: Boolean = false,
    val opening: Boolean = false,
    val said: LocalizedText? = null,
    val waits: Int = 0,
    val over: NavState? = null,
    val seq: Long = 0,
) {
    val open: Boolean get() = room != null

    override fun toString(): String = "CallSheetState(open=$open, busy=$busy, seq=$seq)"
}

/**
 * The video calls of one account: the sheet that starts one and the joins under way. The calls
 * run in [actionScope] (the app's), so leaving the room or the screen loses no answer. A joined
 * call's address goes to [open] and is not kept here; [post] speaks (not after a sign-out, and
 * with the room's name when the person is elsewhere).
 *
 * Which call opens: the one tapped last, where a tap counts until it ended without its call being
 * opened ([CallTaps]).
 */
class CallsModel(
    private val calls: CallCalls,
    private val actionScope: CoroutineScope,
    private val choice: CallChoice,
    /** The app's taps: one is made only for a tap that is not refused. */
    private val taps: CallTaps,
    /** Whether the address is held to be opened: not when a newer tap asked for another call. */
    private val open: (CallOpen) -> Boolean,
    private val post: (OpenRoom, LocalizedText) -> Unit,
    private val log: (String) -> Unit,
    /** [CallRules.HANDED_MS] (tests shorten it). */
    private val handedMs: Long = CallRules.HANDED_MS,
) {
    private class Switches(val mic: Boolean, val cam: Boolean)

    /**
     * A join under way: the newest [tap] that asked for its call; [handed]: its address was handed
     * over, and a tap would only void it while [tap] is still the newest in the app.
     */
    private class Joining(var tap: CallTap) {
        var handed = false
    }

    /**
     * A start and then its [join] under way: the sheet as it was [sent]; [sheet]: the seq of the
     * sheet that shows it, renewed with the join's tap by a sheet opened again for the room;
     * [opening]: the call exists and is being joined; [tapped]: the calls whose Join was tapped
     * meanwhile, its own among them when its card came before the answer.
     */
    private class Starting(val sent: CallSheetState, val switches: Switches, val join: Joining) {
        var sheet: Long = sent.seq
        var opening = false
        val tapped = HashSet<String>()
    }

    private val lock = Any()
    private var seq = 0L
    private val starting = HashMap<OpenRoom, Starting>()

    /** The joins under way by call id; [joiningFlow] has the same ids. */
    private val joins = HashMap<String, Joining>()

    /** The switches of each call started here, by its id: its card's Join uses them. */
    private val own = HashMap<String, Switches>()

    /** Changes at each sign-out: an answer from before it opens nothing, says nothing and touches nothing. */
    private var life = 0L
    private var asking: Job? = null
    private val sheetFlow = MutableStateFlow(CallSheetState())
    private val joiningFlow = MutableStateFlow<Set<String>>(emptySet())

    val sheet: StateFlow<CallSheetState> = sheetFlow.asStateFlow()

    /** The ids of the calls being joined: at most one join per call at a time. */
    val joining: StateFlow<Set<String>> = joiningFlow.asStateFlow()

    /**
     * Opens the start sheet for [room] over [over] and asks what a call there can do; nothing is
     * started. While a start of that room runs, the sheet shows it and takes its end.
     */
    fun openSheet(room: OpenRoom, name: String, direct: Boolean, over: NavState?) = synchronized(lock) {
        val s = sheetFlow.value
        // A double tap.
        if (s.busy || s.room == room) return
        drop()
        val run = starting[room]
        if (run != null) {
            run.sheet = ++seq
            renew(run.join, taps.tap())
            sheetFlow.value = run.sent.copy(name = name, over = over, opening = run.opening, seq = seq)
            return
        }
        sheetFlow.value = CallSheetState(room, name, direct, mic = choice.mic, cam = choice.cam, over = over, seq = ++seq)
        ask(room)
    }

    /** "Retry" after options that could not be had. */
    fun retry() = synchronized(lock) {
        val s = sheetFlow.value
        val room = s.room ?: return
        if ((s.asked as? CallAsked.Failed)?.problem?.retry != true) return
        sheetFlow.value = s.copy(asked = CallAsked.Asking, said = null, waits = s.waits + 1)
        ask(room)
    }

    /** Under [lock]. */
    private fun ask(room: OpenRoom) {
        val mine = seq
        asking = actionScope.launch {
            val asked = try {
                CallAsked.Options(calls.options(room.rid))
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                log("call options failed: ${e.javaClass.simpleName}")
                CallAsked.Failed(CallRules.optionsFailed(e))
            }
            synchronized(lock) {
                if (seq == mine) sheetFlow.value = sheetFlow.value.copy(asked = asked)
            }
        }
    }

    /** The sheet's "Microphone" switch: kept for the next sheet too. */
    fun mic(on: Boolean) = switch { choice.mic = on; it.copy(mic = on) }

    /** The sheet's "Camera" switch. */
    fun cam(on: Boolean) = switch { choice.cam = on; it.copy(cam = on) }

    private fun switch(change: (CallSheetState) -> CallSheetState) = synchronized(lock) {
        val s = sheetFlow.value
        if (CallRules.canStart(s)) sheetFlow.value = change(s)
    }

    /**
     * "Start call": once per tap. Started: the call is joined with the sheet's switches (only
     * those the provider has; else as a card's Join), and the sheet closes when that ended. A
     * sheet the navigation closed before the start's answer lets the start end, but nothing is
     * joined or opened then.
     */
    fun start() {
        val room: OpenRoom
        val run: Starting
        val born: Long
        synchronized(lock) {
            val s = sheetFlow.value
            if (!CallRules.canStart(s)) return
            val shown = CallRules.sheet(s)
            room = s.room ?: return
            val sent = s.copy(busy = true, said = null)
            run = Starting(sent, Switches(shown.mic ?: CallRules.CARD_MIC, shown.cam ?: CallRules.CARD_CAM), Joining(taps.tap()))
            starting[room] = run
            born = life
            sheetFlow.value = sent
        }
        actionScope.launch {
            val id = try {
                calls.start(room.rid)
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                log("call start failed: ${e.javaClass.simpleName}")
                startFailed(room, run, born, e)
                return@launch
            }
            val closed = synchronized(lock) {
                if (life != born) return@launch
                own[id] = run.switches
                if (seq != run.sheet) {
                    starting.remove(room)
                    taps.forget(run.join.tap)
                    // The person found its card: nothing is left to tell.
                    if (id in run.tapped) return@launch
                    return@synchronized true
                }
                // Its card's Join was tapped already: that one goes on, for the newer tap of the two.
                // Handed over before the start's newer tap, it is over: joined again, as with none.
                val running = joins[id]
                val newer = running != null && run.join.tap.no > running.tap.no
                if (running != null && !(running.handed && newer)) {
                    if (newer) renew(running, run.join.tap) else taps.forget(run.join.tap)
                    starting.remove(room)
                    drop()
                    return@launch
                }
                began(id, run.join)
                run.opening = true
                sheetFlow.value = sheetFlow.value.copy(opening = true)
                false
            }
            if (closed) post(room, text("mobile.call.started")) else finishJoin(room, id, run.switches, run.join, run, born)
        }
    }

    private fun startFailed(room: OpenRoom, run: Starting, born: Long, e: Exception) {
        // Signed out meanwhile: the sign-out itself is on its way here.
        val quiet = e is FfiException.NotSignedIn
        val shown = synchronized(lock) {
            if (life != born) return
            starting.remove(room)
            taps.forget(run.join.tap)
            if (seq != run.sheet) return@synchronized quiet
            val s = sheetFlow.value.let { it.copy(busy = false, waits = it.waits + 1) }
            sheetFlow.value = if (quiet) s else when (val end = CallRules.startFailed(e)) {
                is StartEnd.Problem -> s.copy(asked = CallAsked.Failed(end.problem))
                is StartEnd.Said -> s.copy(said = end.text)
            }
            true
        }
        if (!shown) post(room, CallRules.startFailedNotice(e))
    }

    /**
     * Join on the card of call [callId] in [room]: the microphone on, the camera off, or the
     * sheet's switches for a call started here. While that call's address is asked for, the tap only
     * makes it the newest one asked for. In the pause after it was handed over a tap does nothing,
     * unless another call was tapped since: then the address is asked for again.
     */
    fun join(room: OpenRoom, callId: String) {
        val born: Long
        val switches: Switches
        val join: Joining
        synchronized(lock) {
            starting.values.forEach { it.tapped += callId }
            val running = joins[callId]
            if (running != null && !running.handed) {
                renew(running, taps.tap())
                return
            }
            if (running != null && taps.newest(running.tap)) return
            join = Joining(taps.tap())
            began(callId, join)
            switches = own[callId] ?: Switches(CallRules.CARD_MIC, CallRules.CARD_CAM)
            born = life
        }
        actionScope.launch { finishJoin(room, callId, switches, join, run = null, born) }
    }

    /** Under [lock]: [tap] counts for [join] in place of its older one. */
    private fun renew(join: Joining, tap: CallTap) {
        taps.forget(join.tap)
        join.tap = tap
    }

    /** Under [lock]; in place of one that was handed over. */
    private fun began(callId: String, join: Joining) {
        joins[callId] = join
        joiningFlow.value += callId
    }

    /** Under [lock]: [join] is over; a newer one of the same call stays. */
    private fun free(callId: String, join: Joining) {
        if (!join.handed) taps.forget(join.tap)
        if (joins[callId] !== join) return
        joins.remove(callId)
        joiningFlow.value -= callId
    }

    /**
     * Asks for the address of [callId] ([join], in [joins] already) and hands it over, or says why
     * there is none. [run]: the start it follows, null for a card's Join. An address that lost to
     * a newer tap is dropped, and its Join is free at once.
     */
    private suspend fun finishJoin(room: OpenRoom, callId: String, switches: Switches, join: Joining, run: Starting?, born: Long) {
        val link = try {
            calls.join(callId, switches.mic, switches.cam)
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            log("call join failed: ${e.javaClass.simpleName}")
            synchronized(lock) {
                if (life != born) return
                ended(room, run)
                free(callId, join)
            }
            // NotSignedIn: signed out meanwhile, the sign-out itself is on its way here.
            if (e !is FfiException.NotSignedIn) post(room, if (run != null) CallRules.startedNotJoined(e) else CallRules.joinFailed(e))
            return
        }
        // In one step: an address never comes after the sign-out that drops the held one, nor a
        // tap between the handing over and [Joining.handed] (it would void the address).
        synchronized(lock) {
            if (life != born) return
            join.handed = open(CallOpen(room, link.url, link.embedded, started = run != null, join.tap))
            ended(room, run)
            if (!join.handed) {
                free(callId, join)
                return
            }
        }
        delay(handedMs)
        synchronized(lock) {
            if (life == born) free(callId, join)
        }
    }

    /** Under [lock]: the join of [run] has ended, and with it the sheet that shows it. */
    private fun ended(room: OpenRoom, run: Starting?) {
        if (run == null) return
        starting.remove(room)
        if (seq == run.sheet) drop()
    }

    /** The user dismisses the sheet: not before a start was answered; a join goes on without it and opens. */
    fun dismiss() = synchronized(lock) {
        if (CallRules.canLeave(sheetFlow.value)) drop()
    }

    /**
     * The navigation's collector: closes the sheet unless [stays] says the navigation it was opened over is on screen.
     * A start not yet answered joins nothing without its sheet: its tap stops counting (the sheet opened again renews it).
     */
    fun closeUnless(stays: (NavState?) -> Boolean) = synchronized(lock) {
        val s = sheetFlow.value
        if (!s.open || stays(s.over)) return@synchronized
        if (s.busy && !s.opening) s.room?.let { starting[it] }?.let { taps.forget(it.join.tap) }
        drop()
    }

    /** The account signed out or is gone: the sheet closes and what runs ends unheard. */
    fun signedOut() = synchronized(lock) {
        life++
        drop()
        // A held address is the app's to drop, with its tap.
        joins.values.filter { !it.handed }.forEach { taps.forget(it.tap) }
        starting.values.forEach { taps.forget(it.join.tap) }
        joins.clear()
        joiningFlow.value = emptySet()
        starting.clear()
        own.clear()
    }

    /** Under [lock]. */
    private fun drop() {
        asking?.cancel()
        asking = null
        if (sheetFlow.value.open) sheetFlow.value = CallSheetState(seq = ++seq)
    }

    override fun toString(): String = "CallsModel(${sheetFlow.value})"
}
