package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.SuggestIcon
import io.github.sokolcloud.rustket.ffi.SuggestKind
import io.github.sokolcloud.rustket.ffi.Suggestion
import io.github.sokolcloud.rustket.ffi.Suggestions
import io.github.sokolcloud.rustket.ffi.TextEdit
import io.github.sokolcloud.rustket.ffi.applySuggestion
import io.github.sokolcloud.rustket.ffi.suggestDelayMs
import io.github.sokolcloud.rustket.l10n.L10nTable
import kotlin.coroutines.cancellation.CancellationException
import kotlin.math.ceil
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** The facade's plain functions of the suggestions (`apply_suggestion`, `suggest_delay_ms`); a fake in tests. */
interface SuggestCalls {
    /** [text] with `start..end` (UTF-16 units) replaced by [insert] and a space, and where the cursor goes. */
    fun apply(text: String, start: UInt, end: UInt, insert: String): TextEdit

    /** The pause before the second pass (`ask_server`), in milliseconds. */
    fun delayMs(): Long

    companion object {
        val FFI: SuggestCalls = object : SuggestCalls {
            override fun apply(text: String, start: UInt, end: UInt, insert: String): TextEdit =
                applySuggestion(text, start, end, insert)

            override fun delayMs(): Long = suggestDelayMs().toLong()
        }
    }
}

/**
 * A list of suggestions on screen: the facade's answer for the field's [text] with the cursor
 * at [cursor] (UTF-16 units), on the composer's version [base]. [loading]: the server may still
 * add to it (the second pass is under way).
 */
data class SuggestList(
    val text: String,
    val cursor: Int,
    val base: Long,
    val kind: SuggestKind,
    val start: UInt,
    val end: UInt,
    val items: List<Suggestion>,
    val loading: Boolean,
) {
    // The user's text and the rows' names: never in a log line through toString.
    override fun toString(): String = "SuggestList(kind=$kind, items=${items.size}, loading=$loading)"
}

/**
 * The suggestions above the composer of one room's or thread's session (docs/mobile.md,
 * "Suggestions while typing"): asked at every change of the field's text or cursor while the
 * field has the focus and nothing is selected, each change cancelling the call before it; a
 * `pending` answer is shown at once (with a loading mark) and asked again with `ask_server`
 * after [SuggestCalls.delayMs] without a change. The list shown stays until a newer answer
 * replaces it or says there is none, so that typing on never makes it flicker. The app decides
 * nothing of the text: what a trigger is, what is replaced and what is inserted are the
 * facade's. Nothing of it is saved: a restored screen asks again. Thread-safe; [field],
 * [pick] and [dismiss] come from the main thread and only start a coroutine on [scope].
 */
class Suggester(
    private val scope: CoroutineScope,
    /** The open handle of the session; null before it opened or after it closed. */
    private val handle: () -> RoomHandle?,
    private val composer: Composer,
    private val calls: SuggestCalls,
    private val log: (String) -> Unit,
    /** Waits the pause before the second pass (tests hold it). */
    private val pause: suspend (Long) -> Unit = { delay(it) },
) {
    /** The field as the screen last reported it. */
    private class Field(val text: String, val start: Int, val end: Int, val focused: Boolean, val base: Long)

    private val lock = Any()
    private val flow = MutableStateFlow<SuggestList?>(null)
    private var field: Field? = null

    /** The last call started (cancelled or not): the next one starts after its end. */
    private var job: Job? = null

    /** Each change of the field counts one: only the answer to the newest counts. */
    private var seq = 0L

    /** Back hid the list: it stays hidden until the text or the cursor changes. */
    private var dismissed = false
    private var closed = false

    /** The list as asked last; [SuggestRules.shown] says what of it the screen shows. */
    val list: StateFlow<SuggestList?> = flow.asStateFlow()

    /**
     * The field holds [text] with the selection [selStart]..[selEnd], has the focus or not
     * ([focused]), and was built from the composer's version [base]. Main thread.
     */
    fun field(text: String, selStart: Int, selEnd: Int, focused: Boolean, base: Long) = synchronized(lock) {
        if (closed) return@synchronized
        val old = field
        val moved = old == null || old.text != text || old.start != selStart || old.end != selEnd
        if (!moved && old!!.focused == focused) {
            // The same text rebuilt from a newer version: a list asked for it still holds.
            if (old.base != base) {
                field = Field(text, selStart, selEnd, focused, base)
                flow.value = flow.value?.copy(base = base)
            }
            return@synchronized
        }
        field = Field(text, selStart, selEnd, focused, base)
        if (moved) dismissed = false
        val before = job
        before?.cancel()
        val n = ++seq
        if (!focused || selStart != selEnd || text.isEmpty() || dismissed) {
            flow.value = null
            return@synchronized
        }
        // The call before ends before this one starts: a held key keeps one call in flight. The
        // wait is not cancelled with this job, so that its end always follows the end of the one
        // before (a chain of cancelled changes still waits for the last call under way).
        job = scope.launch {
            withContext(NonCancellable) { before?.join() }
            ask(n, text, selStart, base)
        }
    }

    /** The field left the screen (the composer is replaced by a bar, the screen is gone): no list. */
    fun gone() = synchronized(lock) {
        field = null
        hideLocked()
    }

    /**
     * Back: the list hides until the text or the cursor changes; false when none was shown
     * (Back then does what it did before). Main thread.
     */
    fun dismiss(): Boolean = synchronized(lock) {
        val shown = flow.value != null
        dismissed = true
        hideLocked()
        shown
    }

    /**
     * The user tapped [item] of [list]: the text with the item applied (`apply_suggestion` on
     * the text and range [list] was answered for), already in the composer; the field takes it
     * and its cursor. Null, with nothing changed, when [list] is no longer the field's (the text,
     * the cursor or the composer's version moved on) or the screen does not show it. Main thread.
     */
    fun pick(item: Suggestion, list: SuggestList): TextEdit? {
        val edit: TextEdit
        synchronized(lock) {
            val f = field ?: return null
            if (closed || flow.value != list || item !in list.items) return null
            if (f.text != list.text || f.start != list.cursor || f.end != list.cursor || f.base != list.base) return null
            val c = composer.state.value
            if (c.version != list.base || c.text != list.text || SuggestRules.shown(list, c) == null) return null
            edit = calls.apply(list.text, list.start, list.end, item.insert)
            val cursor = edit.cursor.toInt()
            field = Field(edit.text, cursor, cursor, f.focused, list.base)
            hideLocked()
        }
        val cursor = edit.cursor.toInt()
        composer.edit(edit.text, list.base, cursor, cursor)
        // The composer is the one source: an edit it did not take (a save under way, a text
        // replaced meanwhile) leaves the field as it is.
        return edit.takeIf { composer.state.value.text == it.text }
    }

    /** The session ended: nothing is asked any more. */
    fun close() = synchronized(lock) {
        closed = true
        field = null
        hideLocked()
    }

    /**
     * Under [lock]: the call under way is moot, the list hides. [job] stays the last one
     * started, so that the next call still waits for its end.
     */
    private fun hideLocked() {
        job?.cancel()
        seq++
        flow.value = null
    }

    private suspend fun ask(n: Long, text: String, cursor: Int, base: Long) {
        val h = handle() ?: return show(n, text, cursor, base, null, false)
        val first = try {
            h.suggest(text, cursor, false)
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            // A first pass that fails shows nothing; nothing is said.
            log("suggest failed: ${e.javaClass.simpleName}")
            return show(n, text, cursor, base, null, false)
        }
        show(n, text, cursor, base, first, first?.pending == true)
        if (first == null || !first.pending) return
        pause(calls.delayMs())
        val second = try {
            h.suggest(text, cursor, true)
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            log("suggest from the server failed: ${e.javaClass.simpleName}")
            // The room or the session ended: no list. Anything else keeps what the account had.
            val ends = e is FfiException.UnknownRoom || e is FfiException.NotSignedIn
            return show(n, text, cursor, base, if (ends) null else first, false)
        }
        show(n, text, cursor, base, second, false)
    }

    /** The answer [s] for change [n], if it still is the newest: null or no items hide the list. */
    private fun show(n: Long, text: String, cursor: Int, base: Long, s: Suggestions?, loading: Boolean) = synchronized(lock) {
        if (closed || n != seq) return@synchronized
        flow.value = if (s == null || s.items.isEmpty()) {
            null
        } else {
            SuggestList(text, cursor, base, s.kind, s.start, s.end, s.items, loading)
        }
    }
}

/** What a row of the list says: its first line ([title], then the command's [hint]), and its second. */
data class SuggestRow(
    val title: String,
    val hint: LocalizedText?,
    /** The second line as the facade gives it, or else as the app's strings say it ([subtitleText]). */
    val subtitle: String?,
    val subtitleText: LocalizedText?,
) {
    override fun toString(): String = "SuggestRow(hint=${hint?.key}, subtitle=${subtitle != null}, subtitleText=${subtitleText?.key})"
}

/** An arrow key over the list of suggestions ([SuggestRules.move]). */
enum class SuggestKey { UP, DOWN }

object SuggestRules {
    /** A row's least height: a touch target. */
    const val ROW_DP = 48

    /** A row's padding (dp) and its two lines (20 + 16 sp): at font scale 1 its least height. */
    private const val ROW_PADDING_DP = 12
    private const val ROW_TEXT_SP = 36

    /** The title's line (sp). */
    private const val HEADER_TEXT_SP = 20

    /** The list's title line, at least. */
    const val HEADER_DP = 32

    /**
     * [list] as the screen shows it beside the composer [c]: no list of commands while a message
     * is edited or the next send quotes messages (neither can run one); null when none.
     */
    fun shown(list: SuggestList?, c: ComposerState): SuggestList? =
        list?.takeUnless { it.kind == SuggestKind.COMMAND && (c.editing != null || c.quotes.isNotEmpty()) }

    /** The list's title by its kind (the desktop's). */
    fun title(kind: SuggestKind): LocalizedText = text(
        when (kind) {
            SuggestKind.USER -> "room_composer.ac.people"
            SuggestKind.ROOM -> "room_composer.ac.rooms"
            SuggestKind.EMOJI -> "room_composer.ac.emoji"
            SuggestKind.COMMAND -> "room_composer.ac.commands"
        },
    )

    /** The list's [title] with how many rows it has. */
    fun counted(title: String, count: Int): LocalizedText = text("mobile.composer.suggested", "kind" to title, "count" to count.toString())

    /**
     * What [item] shows. A command's hint and description that the server sent as i18n keys
     * (`hint_key`, `subtitle_key`) show the app's string `room_composer.cmd.<key>` when the
     * generated strings have it ([has]) and nothing otherwise; `@all` and `@here` their hint.
     */
    fun row(item: Suggestion, has: (String) -> Boolean = ::generated): SuggestRow {
        fun known(key: String?): LocalizedText? = key?.let { "room_composer.cmd.$it" }?.takeIf(has)?.let { text(it) }
        val broad = if (item.icon is SuggestIcon.Broad) {
            when (item.insert) {
                "@all" -> text("room_composer.ac.all_hint")
                "@here" -> text("room_composer.ac.here_hint")
                else -> null
            }
        } else {
            null
        }
        val subtitle = item.subtitle?.takeIf { it.isNotEmpty() }
        return SuggestRow(
            title = item.title,
            hint = known(item.hintKey),
            subtitle = subtitle,
            subtitleText = if (subtitle != null) null else known(item.subtitleKey) ?: broad,
        )
    }

    /**
     * The row chosen by the keyboard among [count], after [key]: none until Down is pressed, then
     * from row to row, staying at the ends.
     */
    fun move(index: Int?, count: Int, key: SuggestKey): Int? = when {
        count == 0 -> null
        index == null -> 0.takeIf { key == SuggestKey.DOWN }
        else -> (if (key == SuggestKey.DOWN) index + 1 else index - 1).coerceIn(0, count - 1)
    }

    /** What a row's [icon] shows and no text of it says: a person's presence, a room's kind; null: nothing. */
    fun iconText(icon: SuggestIcon): LocalizedText? = when (icon) {
        is SuggestIcon.User -> RowRules.presenceText(icon.status)
        is SuggestIcon.Room -> RowRules.kindText(RowRules.kind(icon.kind))
        else -> null
    }

    /** What a row is read as: its [title], its [second] line, and what its icon says ([iconText]). */
    fun spoken(title: String, second: String?, icon: String?): String = listOfNotNull(title, second, icon).joinToString(", ")

    private fun generated(key: String): Boolean = L10nTable.entry(key) != null

    /**
     * The upper bound of the list's height, title included, at [fontScale]: at most five rows
     * and at most 40 % of the window's part above the keyboard ([aboveKeyboardDp]), at least two
     * rows (a low window: landscape with the keyboard up), and never more than [freeDp], the
     * space really free above the composer (from its top up to the status bar's or the cutout's
     * lower edge: the list may cover the top bar, never a system bar). Where the title leaves no
     * row there, the rows alone; null when not even one fits: no list.
     */
    fun height(aboveKeyboardDp: Int, freeDp: Int, fontScale: Float): SuggestHeight? {
        val scale = fontScale.coerceAtLeast(1f)
        val row = maxOf(ROW_DP, ceil(ROW_PADDING_DP + ROW_TEXT_SP * scale).toInt())
        val header = maxOf(HEADER_DP, ceil(HEADER_TEXT_SP * scale).toInt())
        val five = header + 5 * row
        val two = header + 2 * row
        val max = minOf((aboveKeyboardDp * 2 / 5).coerceIn(two, five), freeDp)
        return when {
            max >= header + row -> SuggestHeight(max, title = true)
            max >= row -> SuggestHeight(max, title = false)
            else -> null
        }
    }
}

/** How high the list may be (dp), and whether it has its [title]. */
data class SuggestHeight(val maxDp: Int, val title: Boolean)
