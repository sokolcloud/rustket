package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.Account
import io.github.sokolcloud.rustket.ffi.ClearAfter
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.Me
import io.github.sokolcloud.rustket.ffi.PresenceStatus
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.StatusClear
import io.github.sokolcloud.rustket.ffi.StatusOptions
import java.time.Instant
import java.time.LocalDate
import java.time.LocalTime
import java.time.ZoneId
import java.time.ZoneOffset
import java.time.ZonedDateTime
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.channels.BufferOverflow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

/** The facade's own-status calls of one account (docs/mobile.md, "Own status"); tests answer them. */
interface StatusCalls {
    suspend fun options(): StatusOptions

    suspend fun setStatus(status: PresenceStatus, clear: StatusClear)

    suspend fun setCustomStatus(id: String, clear: StatusClear)

    suspend fun setStatusText(text: String, clear: StatusClear)

    suspend fun keepStatus()

    companion object {
        fun of(account: Account): StatusCalls = object : StatusCalls {
            override suspend fun options(): StatusOptions = account.statusOptions()

            override suspend fun setStatus(status: PresenceStatus, clear: StatusClear) = account.setStatus(status, clear)

            override suspend fun setCustomStatus(id: String, clear: StatusClear) = account.setCustomStatus(id, clear)

            override suspend fun setStatusText(text: String, clear: StatusClear) = account.setStatusText(text, clear)

            override suspend fun keepStatus() = account.keepStatus()
        }
    }
}

/** "Clear after" as the user picked it in the sheet; none picked: [StatusRules.defaultClear]. */
sealed interface ClearPick {
    data object Never : ClearPick

    /** A preset: sent with the device's UTC offset at the moment of the call. */
    data class After(val after: ClearAfter) : ClearPick

    /** A date and time of the user's choice (Unix ms), in the future. */
    data class At(val atMs: Long) : ClearPick
}

/** A write of the sheet: what the user tapped. */
sealed interface StatusWrite {
    data class Presence(val status: PresenceStatus) : StatusWrite

    data class Custom(val id: String) : StatusWrite {
        // A custom status's id is the server's; still, nothing of it is written out.
        override fun toString(): String = "Custom"
    }

    /** The status text alone (empty: cleared); [recent]: tapped among the recent texts. */
    class Text(val text: String, val recent: Boolean = false) : StatusWrite {
        override fun toString(): String = "Text(length=${text.length})"

        override fun equals(other: Any?): Boolean = other is Text && other.text == text && other.recent == recent

        override fun hashCode(): Int = text.hashCode()
    }

    data object Keep : StatusWrite
}

/** Where the sheet says how the last write ended: under the control it was about, [TOP] when that is not there. */
enum class StatusPart { TOP, PRESENCE, CUSTOM, TEXT, RECENT, CLEAR, KEEP }

/** A sentence the sheet says about the last write: [error] in the error colour; [unsure]: the answer is not known. */
data class StatusSaid(val text: LocalizedText, val error: Boolean, val unsure: Boolean = false)

object StatusRules {
    /** The sentence of a time under "Clear after" that is not in the future. */
    const val PAST_KEY = "later.custom_past"

    /**
     * Under which control [OwnStatusState.said] stands: the write's own ([OwnStatusState.about]), a
     * time in the past under the "Clear after" chips; a control the options no longer offer
     * ([keeps]: whether "Keep this status" shows): above everything. Null: nothing to say.
     */
    fun saidAt(s: OwnStatusState, keeps: Boolean): StatusPart? {
        val said = s.said ?: return null
        val o = s.options ?: return StatusPart.TOP
        val part = when (val w = s.about) {
            is StatusWrite.Presence -> StatusPart.PRESENCE.takeIf { w.status in o.offered }
            is StatusWrite.Custom -> StatusPart.CUSTOM.takeIf { o.custom.any { it.id == w.id } }
            is StatusWrite.Text -> if (w.recent && w.text in o.recentTexts) StatusPart.RECENT else StatusPart.TEXT
            StatusWrite.Keep -> StatusPart.KEEP.takeIf { keeps }
            null -> StatusPart.CLEAR.takeIf { said.text.key == PAST_KEY && o.clearAfter }
        }
        return part?.takeIf { o.textAllowed || it != StatusPart.TEXT && it != StatusPart.RECENT } ?: StatusPart.TOP
    }

    /** The label of a status the user picks: Offline is "Invisible" there. */
    fun labelKey(status: PresenceStatus): LocalizedText = text(
        when (status) {
            PresenceStatus.ONLINE -> "status_menu.online"
            PresenceStatus.AWAY -> "status_menu.away"
            PresenceStatus.BUSY -> "status_menu.busy"
            PresenceStatus.OFFLINE -> "status_menu.invisible"
        },
    )

    /**
     * What a write sends when the user picked nothing under "Clear after": a status pick
     * `Never` (it does not inherit the current expiry, as on the desktop and the web), a text
     * change alone `Current` while the status has an expiry ([hasExpiry]), so that the text
     * does not drop it.
     */
    fun defaultClear(forText: Boolean, hasExpiry: Boolean): StatusClear =
        if (forText && hasExpiry) StatusClear.Current else StatusClear.Never

    /**
     * The facade's value of [pick] at [nowMs] in [zone] (a preset carries the offset there);
     * null for a time that is not in the future any more (refused before any call).
     */
    fun clearOf(pick: ClearPick, nowMs: Long, zone: ZoneId): StatusClear? = when (pick) {
        ClearPick.Never -> StatusClear.Never
        is ClearPick.After -> StatusClear.After(pick.after, utcOffsetMin(nowMs, zone))
        is ClearPick.At -> if (pick.atMs > nowMs) StatusClear.At(pick.atMs) else null
    }

    /** The offset of [zone] from UTC at [nowMs], in minutes, east positive (+420 for UTC+7, +330 for India). */
    fun utcOffsetMin(nowMs: Long, zone: ZoneId): Int =
        zone.rules.getOffset(Instant.ofEpochMilli(nowMs)).totalSeconds / 60

    /** The custom picker's today: the date at [nowMs] (wall-clock Unix ms) in [zone]. */
    fun pickerToday(nowMs: Long, zone: ZoneId): LocalDate = Instant.ofEpochMilli(nowMs).atZone(zone).toLocalDate()

    /** [day] as the date picker counts it: its UTC midnight in Unix ms. */
    fun pickerDay(day: LocalDate): Long = day.atStartOfDay(ZoneOffset.UTC).toInstant().toEpochMilli()

    /** Whether the date picker offers the day at [utcMs] (its UTC midnight): [today] and later only. */
    fun selectableDay(utcMs: Long, today: LocalDate): Boolean = utcMs >= pickerDay(today)

    /** The time the picker starts on: the next whole hour after [nowMs] in [zone]. */
    fun pickerStartTime(nowMs: Long, zone: ZoneId): LocalTime =
        Instant.ofEpochMilli(nowMs).atZone(zone).toLocalTime().plusHours(1).withMinute(0).withSecond(0).withNano(0)

    /**
     * The own presence as the header and the room list's top bar say it: "Invisible" when the
     * user chose it ([chosen], from the status options the sheet last read) and others see them
     * offline ([shown], `Me.status`); otherwise what others see.
     */
    fun ownPresenceText(shown: PresenceStatus, chosen: PresenceStatus?): LocalizedText =
        if (shown == PresenceStatus.OFFLINE && chosen == PresenceStatus.OFFLINE) text("status_menu.invisible") else RowRules.presenceText(shown)

    /** [date] at [time] in [zone] as Unix ms; null unless it lies after [nowMs]. */
    fun customAt(date: LocalDate, time: LocalTime, zone: ZoneId, nowMs: Long): Long? =
        ZonedDateTime.of(date, time, zone).toInstant().toEpochMilli().takeIf { it > nowMs }

    /**
     * Whether the field's [text] can be sent as the status text over the one shown now
     * ([current], `Me.status_text`): it differs from it (as the facade trims), and the shown text
     * is not one the core cut ([cut]: it is shown, not edited; it can only be cleared).
     */
    fun canSubmit(text: String, current: String?, cut: Boolean, max: Int): Boolean =
        !cut && text.length <= max && text.trim() != current.orEmpty().trim()

    /**
     * [new] as an edit of [old] within [max] UTF-16 code units (Kotlin's `String.length`, as the
     * server counts): what the edit put in is cut so the whole fits, never inside a surrogate pair.
     */
    fun fitText(old: String, new: String, max: Int): String {
        if (new.length <= max) return new
        var p = 0
        while (p < old.length && p < new.length && old[p] == new[p]) p++
        var s = 0
        while (s < old.length - p && s < new.length - p && old[old.length - 1 - s] == new[new.length - 1 - s]) s++
        if (p > 0 && Character.isHighSurrogate(new[p - 1])) p--
        if (s > 0 && Character.isLowSurrogate(new[new.length - s])) s--
        val end = new.length - s
        val room = max - p - s
        if (room < 0) return cut(new, max)
        return new.substring(0, p) + cut(new.substring(p, end), room) + new.substring(end)
    }

    /** The first [max] code units of [text], not ending inside a surrogate pair. */
    fun cut(text: String, max: Int): String {
        if (text.length <= max) return text
        var n = max.coerceAtLeast(0)
        if (n > 0 && Character.isHighSurrogate(text[n - 1])) n--
        return text.substring(0, n)
    }

    /** Whether an expiry ([atMs], `Me.status_expires_at_ms`) is still ahead at [nowMs]: one already past has passed. */
    fun expiryAhead(atMs: Long?, nowMs: Long): Boolean = atMs != null && atMs > nowMs

    /**
     * "Clears …" of an expiry at [atMs]: its time of day when that is [today] in [zone], else
     * date and time ([time], [stamp]: the app's formats, the device's 12/24-hour switch).
     */
    fun clearsAtText(atMs: Long, today: LocalDate, zone: ZoneId, time: (Long) -> String, stamp: (Long) -> String): LocalizedText =
        text("quiet.clears_at", "time" to SavedText.label(atMs, today, zone, time, stamp))

    /**
     * The sentence of how [write] ended with [e] (null: done, nothing to say). Only a refusal, a
     * rate limit, `NotConnected`, `NotSignedIn`, the cleartext rule, `Unsupported` and
     * `InvalidArgument` mean nothing was done; `Network`, `Timeout`, `Server`, `Internal` and
     * anything else mean the answer is not known ([StatusSaid.unsure]): the app never sends it
     * again by itself.
     */
    fun errorText(write: StatusWrite, e: Throwable?): StatusSaid? {
        if (e == null) return null
        val kind = (e as? FfiException)?.let { ErrorText.info(it).kind }
        fun refused(t: LocalizedText) = StatusSaid(t, error = true)
        return when {
            kind is ErrorKind.Refused -> when (kind.refusal) {
                Refusal.NOT_ALLOWED -> refused(
                    if (write is StatusWrite.Presence || write is StatusWrite.Custom) text("status_menu.not_allowed") else text("admin.not_allowed"),
                )
                else -> refused(ErrorText.refusal(kind.refusal, null))
            }
            kind is ErrorKind.RateLimited -> refused(ErrorText.rateLimited(kind.retryAfterMs))
            kind == ErrorKind.NotConnected -> refused(text("mobile.admin.not_connected"))
            kind == ErrorKind.NotSignedIn -> refused(text("mobile.error.not_signed_in"))
            kind == ErrorKind.AccountStopped -> refused(text("mobile.error.account_stopped"))
            kind == ErrorKind.CleartextNotAllowed -> refused(text("mobile.add_server.https_only"))
            kind == ErrorKind.Unsupported -> refused(text("mobile.status.unsupported"))
            kind == ErrorKind.InvalidArgument -> refused(text("mobile.status.invalid"))
            else -> StatusSaid(text("mobile.status.maybe_set"), error = true, unsure = true)
        }
    }

    /** [said] as a notice once the sheet is closed: a refusal says that the status did not change. */
    fun notice(said: StatusSaid): LocalizedText =
        if (said.unsure) said.text else text("mobile.status.failed_why", "why" to said.text)

    /** The sentence of the sheet's options that could not be read. */
    fun readFailure(e: FfiException): LocalizedText = when (ErrorText.info(e).kind) {
        ErrorKind.NotSignedIn -> text("mobile.error.not_signed_in")
        else -> ErrorText.room(e)
    }
}

/**
 * The status sheet of one account: open or closed, the [StatusOptions] read when it opens, after
 * each write's answer and when the account's state changes while it is open ([stateChanged]),
 * what the user typed ([OwnStatusState.typed]) and picked under "Clear after", and the write
 * under way. Nothing is shown as set before the facade's state says so.
 *
 * A write is the user's own tap, sent once: one at a time ([OwnStatusState.busy]), only while the
 * options say `can_send`, in [actionScope] (the app's), so closing the sheet does not stop it.
 * Its end: `Ok` shows the facade's new state (the sheet closes after a text was set, and stays
 * open after a status pick so that a text can follow); a refusal says why; an answer not known
 * keeps what the user chose and typed, with the "may have been set" line. Once the sheet is
 * closed a failure is said by [post]. Never repeated by the app.
 *
 * Lives in memory only (per account, for the life of the process): a rotation keeps it, a
 * process death does not bring the sheet back.
 */
class OwnStatusModel(
    private val calls: StatusCalls,
    private val scope: CoroutineScope,
    private val actionScope: CoroutineScope,
    /** Wall-clock Unix milliseconds (expiries are moments in calendar time). */
    private val wallClock: () -> Long,
    private val zone: () -> ZoneId,
    /** The state's own user now (`AccountSnapshot.me`). */
    private val me: () -> Me?,
    private val post: (LocalizedText) -> Unit,
    private val log: (String) -> Unit,
) {
    private val lock = Any()
    private var reads = 0L
    private var readJob: Job? = null
    /** The reads up to this one began before the last unknown outcome: only a later one that succeeds clears its line. */
    private var unsureAt = 0L
    private val stateFlow = MutableStateFlow(OwnStatusState())

    val state: StateFlow<OwnStatusState> = stateFlow.asStateFlow()

    private val textSetFlow = MutableSharedFlow<String>(extraBufferCapacity = 1, onBufferOverflow = BufferOverflow.DROP_OLDEST)

    /** A text that was set and closed the sheet (empty: cleared), once: for a screen reader, which sees only the sheet go. */
    val textSet: SharedFlow<String> = textSetFlow.asSharedFlow()

    /** Opens the sheet and reads the options; what a write under way shows stays. */
    fun open() = synchronized(lock) {
        val s = stateFlow.value
        if (s.open) return
        stateFlow.value = if (s.busy != null) s.copy(open = true) else OwnStatusState(open = true, options = s.options, connected = s.connected)
        read()
    }

    /** Closes the sheet: a write under way goes on (its failure is then said by [post]). */
    fun close() = synchronized(lock) {
        if (!stateFlow.value.open) return
        reads++
        readJob?.cancel()
        stateFlow.update { it.copy(open = false, loading = false) }
    }

    /**
     * The navigation's collector: closes the sheet unless [shown] (read under the lock, against the
     * navigation as it is now), so that a late pass for an older state cannot close a sheet opened since.
     */
    fun closeUnless(shown: () -> Boolean) {
        deciding?.invoke()
        synchronized(lock) { if (!shown()) close() }
    }

    /** A test's seam: runs first in [closeUnless], before the lock (a test stalls the navigation's collector there). */
    @Volatile internal var deciding: (() -> Unit)? = null

    /** The account's state changed: an open sheet reads its options again. */
    fun stateChanged() = synchronized(lock) {
        if (stateFlow.value.open) read()
    }

    /**
     * The field's text, as the user edits it (null: it shows the text of the state); taken only
     * while a write takes a tap. False when refused: the field then shows the model's text again.
     */
    fun type(text: String): Boolean = synchronized(lock) {
        if (!editable()) return false
        stateFlow.update { it.copy(typed = text) }
        true
    }

    /** "Clear after": [pick], or none (the default). */
    fun pickClear(pick: ClearPick?) = synchronized(lock) {
        stateFlow.update { it.copy(clear = pick, said = if (it.said?.text?.key == StatusRules.PAST_KEY) null else it.said) }
    }

    /** A date and time the user picked that is not in the future: said, nothing kept. */
    fun pastTime() = synchronized(lock) {
        stateFlow.update { it.copy(said = StatusSaid(text(StatusRules.PAST_KEY), error = true), about = null) }
    }

    /** Whether a write takes a tap now: [editable], and the account connected. */
    fun takesATap(s: OwnStatusState = stateFlow.value): Boolean = editable(s) && s.connected

    /** Whether a write is offered: as [takesATap], also while one runs (its control keeps the focus; a second tap is refused). */
    fun offersWrites(s: OwnStatusState = stateFlow.value): Boolean = s.open && s.connected && s.options?.canSend == true

    /** Whether the text field takes an edit: the sheet is open, its options allow sending and none runs (typing needs no connection). */
    fun editable(s: OwnStatusState = stateFlow.value): Boolean = s.open && s.busy == null && s.options?.canSend == true

    /** The account's connection ([StatusText.online]): writes wait for it; what was typed stays. */
    fun connected(connected: Boolean) = synchronized(lock) {
        stateFlow.update { it.copy(connected = connected) }
    }

    fun setStatus(status: PresenceStatus) {
        val o = stateFlow.value.options ?: return
        if (status !in o.offered) return
        write(StatusWrite.Presence(status), forText = false)
    }

    fun setCustom(id: String) {
        val o = stateFlow.value.options ?: return
        if (o.custom.none { it.id == id }) return
        write(StatusWrite.Custom(id), forText = false)
    }

    /** Sends the field's text (only when [StatusRules.canSubmit]). */
    fun submitText() {
        val s = stateFlow.value
        val o = s.options ?: return
        val m = me()
        val typed = s.typed ?: return
        if (!o.textAllowed || !StatusRules.canSubmit(typed, m?.statusText, m?.statusTextCut == true, o.textMax.toInt())) return
        write(StatusWrite.Text(typed), forText = true)
    }

    /** "Clear status message" (also of a text the core cut). */
    fun clearText() {
        val o = stateFlow.value.options ?: return
        if (!o.textAllowed || me()?.statusText.isNullOrEmpty()) return
        write(StatusWrite.Text(""), forText = true)
    }

    /** A recent text: put in the field and sent. */
    fun useRecent(text: String) {
        val o = stateFlow.value.options ?: return
        if (!o.textAllowed || text !in o.recentTexts) return
        synchronized(lock) { if (takesATap()) stateFlow.update { it.copy(typed = text) } }
        write(StatusWrite.Text(text, recent = true), forText = true)
    }

    /** "Keep this status": while the status has an expiry ahead. */
    fun keep() {
        if (!StatusRules.expiryAhead(me()?.statusExpiresAtMs, wallClock())) return
        write(StatusWrite.Keep, forText = false)
    }

    private fun write(w: StatusWrite, forText: Boolean) {
        val clear: StatusClear
        synchronized(lock) {
            val s = stateFlow.value
            if (!takesATap(s)) return
            val now = wallClock()
            // "Keep this status" takes no "Clear after"; where the server clears nothing, none is sent.
            val pick = s.clear.takeIf { s.options?.clearAfter == true && w != StatusWrite.Keep }
            clear = if (pick != null) {
                // A time that passed while the sheet was open: refused before any call.
                StatusRules.clearOf(pick, now, zone()) ?: run {
                    stateFlow.value = s.copy(said = StatusSaid(text(StatusRules.PAST_KEY), error = true), about = null, clear = null)
                    return
                }
            } else {
                StatusRules.defaultClear(forText, StatusRules.expiryAhead(me()?.statusExpiresAtMs, now))
            }
            stateFlow.value = s.copy(busy = w, said = null, about = null)
        }
        actionScope.launch {
            val error = try {
                when (w) {
                    is StatusWrite.Presence -> calls.setStatus(w.status, clear)
                    is StatusWrite.Custom -> calls.setCustomStatus(w.id, clear)
                    is StatusWrite.Text -> calls.setStatusText(w.text, clear)
                    StatusWrite.Keep -> calls.keepStatus()
                }
                null
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                e
            }
            // Only the kinds: never the text.
            if (error != null) log("own status ${w.javaClass.simpleName} failed: ${error.javaClass.simpleName}")
            val said = StatusRules.errorText(w, error)
            val shown = synchronized(lock) {
                val s = stateFlow.value
                if (!s.open) {
                    stateFlow.value = s.copy(busy = null)
                    return@synchronized false
                }
                stateFlow.value = when {
                    // Done: the facade's state shows it. A text set closes the sheet.
                    said == null && w is StatusWrite.Text -> s.copy(open = false, busy = null, typed = null, clear = null, said = null, about = null)
                    said == null -> s.copy(busy = null, clear = null, said = null, about = null)
                    // Not known, or refused: what the user chose and typed stays.
                    else -> s.copy(busy = null, said = said, about = w)
                }
                if (said == null && w is StatusWrite.Text) textSetFlow.tryEmit(w.text)
                if (stateFlow.value.open) read()
                // That read is the write's own: a later one clears the line of an unknown outcome.
                if (said?.unsure == true) unsureAt = reads
                true
            }
            if (!shown && said != null) post(StatusRules.notice(said))
        }
    }

    /** Under [lock]. */
    private fun read() {
        val mine = ++reads
        readJob?.cancel()
        stateFlow.update { it.copy(loading = it.options == null, readFailure = null) }
        readJob = scope.launch {
            val answer = try {
                Result.success(calls.options())
            } catch (e: CancellationException) {
                throw e
            } catch (e: FfiException) {
                Result.failure(e)
            }
            synchronized(lock) {
                if (mine != reads) return@launch
                answer.fold(
                    onSuccess = { o ->
                        // A read begun after an unknown outcome shows what the server has: its line goes.
                        val known = mine > unsureAt
                        stateFlow.update {
                            if (known && it.said?.unsure == true) {
                                it.copy(options = o, loading = false, readFailure = null, said = null, about = null)
                            } else {
                                it.copy(options = o, loading = false, readFailure = null)
                            }
                        }
                    },
                    onFailure = { e ->
                        log("status options failed: ${e.javaClass.simpleName}")
                        stateFlow.update { it.copy(loading = false, readFailure = StatusRules.readFailure(e as FfiException)) }
                    },
                )
            }
        }
    }

    override fun toString(): String = "OwnStatusModel(${stateFlow.value})"
}

/**
 * The status sheet's state: [open]; the [options] last read ([loading] until the first answer;
 * [readFailure] when they could not be read); [typed] the field's text as edited (null: the
 * state's text); [clear] the "Clear after" pick (null: the default); [busy] the write under way;
 * [said] how the last one ended, [about] the write it is about (none for a time in the past); [connected] whether
 * the account is connected ([StatusText.online]: no write is sent while it is not).
 */
data class OwnStatusState(
    val open: Boolean = false,
    val options: StatusOptions? = null,
    val loading: Boolean = false,
    val readFailure: LocalizedText? = null,
    val typed: String? = null,
    val clear: ClearPick? = null,
    val busy: StatusWrite? = null,
    val said: StatusSaid? = null,
    val about: StatusWrite? = null,
    val connected: Boolean = true,
) {
    /** The write whose answer is not known. */
    val unsure: StatusWrite? get() = about.takeIf { said?.unsure == true }

    // The texts (typed, recent, custom names) are never written out.
    override fun toString(): String =
        "OwnStatusState(open=$open, options=${options != null}, loading=$loading, readFailure=${readFailure != null}, " +
            "typed=${typed?.length}, clear=$clear, busy=$busy, said=${said != null}, about=$about, connected=$connected)"
}

object StatusSheetRules {
    /** Whether the account screen of [serverId] is on screen in [nav]: the status sheet lives over it and closes with it. */
    fun onScreen(nav: NavState, serverId: String): Boolean =
        nav.accountScreen == serverId && nav.notices != serverId && nav.appSettings != serverId && nav.profile != serverId &&
            nav.addServer == null && !nav.diagnostics
}
