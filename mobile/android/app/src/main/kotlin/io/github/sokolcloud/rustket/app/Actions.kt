package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.Delivery
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.MessageAction
import io.github.sokolcloud.rustket.ffi.MessageBody
import io.github.sokolcloud.rustket.ffi.MessageRow
import io.github.sokolcloud.rustket.ffi.ReactionStub
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.SendAvailability
import io.github.sokolcloud.rustket.ffi.WhoReacted
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

/** An entry of a message's menu, in the desktop's order ([MenuRules.entries]). */
enum class MenuItem(val key: String, val group: Int) {
    REPLY_THREAD("room_timeline.act_reply_thread", 0),
    QUOTE("room_timeline.act_quote", 0),
    REACTIONS("room_timeline.act_reactions", 0),
    COPY_TEXT("room_timeline.act_copy_text", 1),
    SELECT_TEXT("mobile.room.select_text", 1),
    COPY_LINK("room_timeline.act_copy_link", 1),
    FORWARD("room_timeline.act_forward", 1),
    EDIT("room_timeline.act_edit", 2),
    PIN("room_timeline.act_pin", 2),
    UNPIN("room_timeline.act_unpin", 2),
    STAR("room_timeline.act_star", 2),
    UNSTAR("room_timeline.act_unstar", 2),
    MARK_UNREAD("room_timeline.act_mark_unread", 2),
    START_DISCUSSION("room_timeline.act_start_discussion", 2),
    FOLLOW("room_timeline.act_follow", 2),
    UNFOLLOW("room_timeline.act_unfollow", 2),
    REPORT("room_timeline.act_report", 3),
    REPORT_USER("moderation.act_report_user", 3),
    DELETE("room_timeline.act_delete", 3),
}

object MenuRules {
    /**
     * Whether the facade may list actions for [row]: a message of the server (sent, not only on
     * this device), with a text, an encrypted body or attachments, not a system message or a
     * removed one. The facade lists nothing for the others (`message_actions`), so their menu
     * is the app's own ([TEXT]) for a row with text.
     */
    fun mayAct(row: MessageRow): Boolean =
        row.delivery == Delivery.Sent && !row.ephemeral && (row.body is MessageBody.Rich || row.body is MessageBody.Encrypted)

    /** What the app itself offers for a row with text: "Copy text" and, right after it, "Select text…". */
    val TEXT = listOf(MenuItem.COPY_TEXT, MenuItem.SELECT_TEXT)

    /**
     * The menu's entries for the facade's [actions] (in its order), with the app's own ([TEXT])
     * for a row with text ([hasText]) where the desktop's menu has it (after "Who reacted",
     * before "Copy link"). "React" is the row of quick reactions above them ([quick]), not an
     * entry.
     */
    fun entries(actions: List<MessageAction>, hasText: Boolean): List<MenuItem> {
        val out = ArrayList<MenuItem>(actions.size + TEXT.size)
        var copied = !hasText
        for (a in actions) {
            val item = when (a) {
                MessageAction.REACT -> null
                MessageAction.REPLY_IN_THREAD -> MenuItem.REPLY_THREAD
                MessageAction.QUOTE -> MenuItem.QUOTE
                MessageAction.REACTIONS -> MenuItem.REACTIONS
                MessageAction.COPY_LINK -> MenuItem.COPY_LINK
                MessageAction.FORWARD -> MenuItem.FORWARD
                MessageAction.EDIT -> MenuItem.EDIT
                MessageAction.PIN -> MenuItem.PIN
                MessageAction.UNPIN -> MenuItem.UNPIN
                MessageAction.STAR -> MenuItem.STAR
                MessageAction.UNSTAR -> MenuItem.UNSTAR
                MessageAction.MARK_UNREAD -> MenuItem.MARK_UNREAD
                MessageAction.START_DISCUSSION -> MenuItem.START_DISCUSSION
                MessageAction.DELETE -> MenuItem.DELETE
                MessageAction.FOLLOW -> MenuItem.FOLLOW
                MessageAction.UNFOLLOW -> MenuItem.UNFOLLOW
                MessageAction.REPORT -> MenuItem.REPORT
                MessageAction.REPORT_USER -> MenuItem.REPORT_USER
            } ?: continue
            if (!copied && item.group >= MenuItem.COPY_TEXT.group) {
                out += TEXT
                copied = true
            }
            out += item
        }
        if (!copied) out += TEXT
        return out
    }

    /** Whether the menu starts with the quick reactions. */
    fun quick(actions: List<MessageAction>): Boolean = MessageAction.REACT in actions

    /** How long after the menu filled a tap is still taken for one meant for the empty menu. */
    const val ARM_MS = 300L
}

/** The message menu of the open room. */
sealed interface MenuState {
    data object Closed : MenuState

    /**
     * The menu of [row] ([model]: its body as drawn, for a quote's bar and the copied text).
     * [entries] is null while the facade's answer is awaited (nothing can be tapped then);
     * [quick]: the quick reactions head it. Taps are taken from [armedAtMs] on.
     */
    data class Open(
        val row: MessageRow,
        val model: MessageModel,
        val entries: List<MenuItem>?,
        val quick: Boolean,
        val armedAtMs: Long,
        val seq: Long,
    ) : MenuState {
        val id: String get() = row.id

        fun takesTap(nowMs: Long): Boolean = entries != null && nowMs >= armedAtMs

        // The user's data: never in a log line through toString.
        override fun toString(): String = "Open(entries=$entries, quick=$quick)"
    }
}

/** A reaction of the quick row or the picker, given by the user already ([givenKey]) or not. */
data class QuickReaction(val emoji: String, val givenKey: String?)

object QuickRules {
    /**
     * The emoji Rocket.Chat's mobile app offers first when nothing was used yet (its
     * `DEFAULT_EMOJIS`: clap, +1, heart_eyes, grinning, thinking_face, smiley).
     */
    val DEFAULT = listOf("👏", "👍", "😍", "😀", "🤔", "😃")

    /** An emoji without its variation selectors: `👍️` and `👍` are one. */
    fun bare(emoji: String): String = emoji.replace("️", "")

    /** [emojis] with what the user gave already among [reactions] (their key, which removes it). */
    fun row(emojis: List<String>, reactions: List<ReactionStub>): List<QuickReaction> = emojis.map { e ->
        val b = bare(e)
        QuickReaction(e, reactions.firstOrNull { it.mine && it.imageUrl == null && bare(it.emoji) == b }?.key)
    }

    /** What a tap on [q] asks: (reaction, on). A given one is removed by its own key. */
    fun tap(q: QuickReaction): Pair<String, Boolean> = q.givenKey?.let { it to false } ?: (q.emoji to true)
}

/** A group of the small reaction picker: its title (the desktop's) and its emoji. */
data class EmojiGroup(val titleKey: String, val emoji: List<String>)

/**
 * The small picker: common Unicode emoji in a few groups, no search, no skin tones, none of the
 * server's own (the full picker comes with the input helpers). Each is one the facade maps to a
 * key of the server (`rustket-core/data/emoji.tsv`, checked by a test).
 */
object PickerEmoji {
    val GROUPS: List<EmojiGroup> = listOf(
        EmojiGroup(
            "room_composer.emoji.people",
            listOf(
                "😀", "😃", "😄", "😁", "😆", "😅", "😂", "🤣", "😊", "😇", "🙂", "😉", "😍", "🥰", "😘", "😋",
                "😎", "🤩", "🤔", "🤨", "😐", "😑", "😶", "🙄", "😏", "😬", "😌", "😔", "😴", "😷", "🤯", "😕",
                "😟", "😮", "😲", "😳", "🥺", "😢", "😭", "😱", "😤", "😡", "👍", "👎", "👌", "✌️", "🤞", "👏",
                "🙌", "🙏", "💪", "👋", "🤝", "👀",
            ),
        ),
        EmojiGroup(
            "room_composer.emoji.nature",
            listOf("🐶", "🐱", "🦊", "🐻", "🐼", "🐵", "🐧", "🦄", "🐝", "🌸", "🌹", "🌻", "🍀", "🔥", "⭐", "🌈", "☀️", "❄️"),
        ),
        EmojiGroup("room_composer.emoji.food", listOf("🍎", "🍕", "🍔", "🍟", "🍰", "🎂", "🍫", "🍿", "☕", "🍺", "🍷", "🥂")),
        EmojiGroup("room_composer.emoji.activities", listOf("🎉", "🎊", "🎁", "🏆", "⚽", "🎮", "🎵", "🎯")),
        EmojiGroup("room_composer.emoji.travel", listOf("🚀", "✈️", "🚗", "🏠")),
        EmojiGroup("room_composer.emoji.objects", listOf("💡", "📌", "📎", "💻", "📱", "⏰", "🔔", "🔒")),
        EmojiGroup("room_composer.emoji.symbols", listOf("❤️", "💔", "💯", "✅", "❌", "❓", "❗", "⚠️", "✨", "💤")),
    )
}

/** Who reacted to a message, in a sheet: a copy taken when it opened. */
sealed interface WhoState {
    data object Closed : WhoState

    data class Loading(val id: String) : WhoState

    data class Ready(val id: String, val who: WhoReacted) : WhoState {
        override fun toString(): String = "Ready(reactions=${who.reactions.size})"
    }

    data class Failed(val id: String, val why: LocalizedText) : WhoState
}

/** The question before a delete, from the menu or from an emptied edit ([fromEdit]: the desktop's words for that). */
data class DeleteState(val id: String, val fromEdit: Boolean, val busy: Boolean = false, val error: LocalizedText? = null)

/** A reaction whose call has not answered yet ([glyph]: its emoji without variation selectors). */
data class BusyReaction(val id: String, val key: String, val glyph: String)

object ReactRules {
    /** Whether chip [chip] of message [id] has a call under way (by its key, or by the emoji a quick tap gave). */
    fun busy(busy: Set<BusyReaction>, id: String, chip: ReactionStub): Boolean {
        val glyph = QuickRules.bare(chip.emoji)
        return busy.any { it.id == id && (it.key == chip.key || chip.imageUrl == null && it.glyph == glyph) }
    }
}

object EditRules {
    /** Whether leaving the room asks first: an edit whose text differs from the message's. */
    fun asksBeforeLeaving(state: ComposerState): Boolean = state.editing?.let { it.changed && !it.saving } == true

    /**
     * Whether the room's composer keeps its edit when the room is left without the question
     * (a link, a notification, a closure): a changed edit or one being saved waits there, so its
     * text is never lost unasked; an unchanged one goes.
     */
    fun keptOnLeave(state: ComposerState): Boolean = state.editing?.let { it.changed || it.saving } == true

    /** The start of [source] the bar shows: its first line that is not blank, at most [ReplyRules.EXCERPT] characters. */
    fun excerpt(source: String): String {
        // Bounded however long the text is: only its start is looked at.
        val head = if (source.length > HEAD) source.substring(0, HEAD) else source
        val line = head.lineSequence().firstOrNull { it.isNotBlank() }?.trim().orEmpty()
        if (line.length <= ReplyRules.EXCERPT) return line
        val n = ReplyRules.EXCERPT
        val end = if (Character.isHighSurrogate(line[n - 1])) n - 1 else n
        return line.substring(0, end) + "…"
    }

    private const val HEAD = 4096
}

/** The keys of the who-reacted list: by position, since a reaction may list a user twice (the facade copies what the server stores). */
object WhoRules {
    fun headKey(reaction: Int): String = "r$reaction"
    fun userKey(reaction: Int, position: Int): String = "u$reaction/$position"
    fun moreUsersKey(reaction: Int): String = "m$reaction"
    const val MORE_KEY = "more"

    /** Every key the list shows for [who], in its order. */
    fun keys(who: WhoReacted): List<String> = buildList {
        for ((i, r) in who.reactions.withIndex()) {
            add(headKey(i))
            r.users.indices.forEach { add(userKey(i, it)) }
            if (r.moreUsers > 0u) add(moreUsersKey(i))
        }
        if (who.moreReactions > 0u) add(MORE_KEY)
    }
}

object ClipboardRules {
    /**
     * Runs [put], which hands a text to the system's clipboard, and gives the sentence for one it
     * did not take (more than it holds, say); null when it took it.
     */
    inline fun refused(put: () -> Unit): LocalizedText? = try {
        put()
        null
    } catch (e: CancellationException) {
        throw e
    } catch (_: RuntimeException) {
        text("room_timeline.action_failed", "action" to text("room_timeline.act_copy_text"))
    }

    /**
     * What the app says after a copy on Android [sdk]: nothing from 13 on (the system shows its
     * own confirmation), a short line before. A copy of a [cut] text says so on every version:
     * the system's confirmation does not.
     */
    fun confirmation(sdk: Int, link: Boolean, cut: Boolean = false): LocalizedText? = when {
        cut && !link -> text("room_timeline.copied_beginning")
        sdk >= TIRAMISU -> null
        else -> text(if (link) "room_timeline.link_copied" else "room_timeline.copied")
    }

    /** Whether a copy of [body] holds only the beginning of the message's text (the core or the row cut it). */
    fun cut(body: MessageBody): Boolean = body is MessageBody.Rich && body.textCut

    private const val TIRAMISU = 33
}

/**
 * The sentence of a failed message action (a refusal by its kind, [send]: the room's header now):
 * [of] for what only reads, [ofWrite] for what changes something.
 */
object ActionText {
    fun of(e: FfiException, send: SendAvailability?): LocalizedText {
        val info = ErrorText.info(e)
        return when (val kind = info.kind) {
            is ErrorKind.Refused -> ErrorText.refusal(kind.refusal, send)
            is ErrorKind.MessageTooLong -> text("room_composer.too_long", "count" to kind.max.toLong())
            ErrorKind.EncryptionRequired -> SendText.encryptionRequired(send)
            ErrorKind.UnknownRoom -> text("mobile.room.closed_gone")
            else -> ErrorText.room(info)
        }
    }

    /** Of a write: whether it may have happened comes first ([WriteRules]). */
    fun ofWrite(e: Throwable, send: SendAvailability?): LocalizedText = when {
        e !is FfiException || WriteRules.mayHaveHappened(e) -> text("mobile.action.maybe_done")
        e is FfiException.NotConnected -> text("mobile.admin.not_connected")
        else -> of(e, send)
    }

    fun gone(e: Throwable): Boolean = e is FfiException.Refused && e.refusal == Refusal.MESSAGE_GONE
}

/**
 * What the user does with a message of the open room: the menu ([openMenu], filled with
 * `message_actions`, asked again each time), reactions (a chip, the quick row, the picker: no
 * change before the timeline shows it; one call per reaction at a time), who reacted, edit (in
 * [composer]), delete (asked first) and the link. Every call but a save runs on [scope], the
 * room session's: leaving the room stops waiting for the answers (the facade still finishes what
 * it started); a save waits on [appScope] (its answer ends the edit in the room's composer). No
 * sentence of this room shows after it is left. [handle] is null once the room is left.
 */
class MessageActions(
    private val scope: CoroutineScope,
    /** Outlives the room's session: a save runs to its answer there ([save]). */
    private val appScope: CoroutineScope,
    private val handle: () -> RoomHandle?,
    private val composer: Composer,
    private val post: (LocalizedText) -> Unit,
    private val log: (String) -> Unit,
    /** The room's header now: a `RoomNotWritable` refusal says its reason. */
    private val send: () -> SendAvailability?,
    /** Says a sentence also after the room was left ([markUnread]). */
    private val tell: (LocalizedText) -> Unit = post,
    /** The room was marked unread: the app goes back to the room list. */
    private val leave: () -> Unit = {},
    /** A monotonic clock in milliseconds: the menu's arming never follows the wall clock. */
    private val clock: () -> Long = { System.nanoTime() / 1_000_000 },
) {
    private val menuFlow = MutableStateFlow<MenuState>(MenuState.Closed)
    private val busyFlow = MutableStateFlow<Set<BusyReaction>>(emptySet())
    private val pickerFlow = MutableStateFlow<String?>(null)
    private val whoFlow = MutableStateFlow<WhoState>(WhoState.Closed)
    private val deleteFlow = MutableStateFlow<DeleteState?>(null)
    private val leavingFlow = MutableStateFlow(false)
    private val followingFlow = MutableStateFlow<Set<String>>(emptySet())
    private var seq = 0L
    private var editing = false

    val menu: StateFlow<MenuState> = menuFlow.asStateFlow()

    /** Reactions whose call has not answered: their chips show busy and take no tap. */
    val busy: StateFlow<Set<BusyReaction>> = busyFlow.asStateFlow()

    /** The message the picker reacts to; null: closed. */
    val picker: StateFlow<String?> = pickerFlow.asStateFlow()
    val who: StateFlow<WhoState> = whoFlow.asStateFlow()
    val delete: StateFlow<DeleteState?> = deleteFlow.asStateFlow()

    /** Leaving the room waits for the user's answer about a changed edit. */
    val leaving: StateFlow<Boolean> = leavingFlow.asStateFlow()

    /** Threads (by their parent's id) whose follow or unfollow has not answered: their bell is off. */
    val following: StateFlow<Set<String>> = followingFlow.asStateFlow()

    /**
     * A long press on [row] ([model]: as drawn; [hasText]: it has text to copy). A row the facade
     * lists nothing for ([MenuRules.mayAct]) gets the app's own menu at once, or none; otherwise
     * the menu opens empty and fills with the facade's answer.
     */
    fun openMenu(row: MessageRow, model: MessageModel, hasText: Boolean) {
        val n = synchronized(this) { ++seq }
        if (!MenuRules.mayAct(row)) {
            if (hasText) menuFlow.value = MenuState.Open(row, model, MenuRules.TEXT, false, clock(), n)
            return
        }
        val h = handle() ?: return
        menuFlow.value = MenuState.Open(row, model, null, false, Long.MAX_VALUE, n)
        scope.launch {
            val answer = try {
                h.messageActions(row.id)
            } catch (e: CancellationException) {
                throw e
            } catch (e: FfiException) {
                log("actions refused: ${e.javaClass.simpleName}")
                if (closeMenu(n)) post(ActionText.of(e, send()))
                return@launch
            } catch (e: Exception) {
                log("actions failed: ${e.javaClass.simpleName}")
                closeMenu(n)
                return@launch
            }
            val entries = MenuRules.entries(answer, hasText)
            val quick = MenuRules.quick(answer)
            menuFlow.update { m ->
                when {
                    m !is MenuState.Open || m.seq != n -> m
                    entries.isEmpty() && !quick -> MenuState.Closed
                    else -> m.copy(entries = entries, quick = quick, armedAtMs = clock() + MenuRules.ARM_MS)
                }
            }
        }
    }

    /** Closes menu [n] if it is still the open one; true when it was. */
    private fun closeMenu(n: Long): Boolean {
        var closed = false
        menuFlow.update { m -> if (m is MenuState.Open && m.seq == n) MenuState.Closed.also { closed = true } else m }
        return closed
    }

    fun dismissMenu() {
        menuFlow.value = MenuState.Closed
    }

    /**
     * A tap on [item] of the open menu: the menu closes and the entry is returned for the
     * screen to do (quote, copy, select) after the calls here (who reacted, the link, edit, delete) have
     * started; null when the menu is not filled yet or was filled a moment ago (a tap meant for
     * the empty menu).
     */
    fun choose(item: MenuItem): MenuState.Open? {
        val m = menuFlow.value as? MenuState.Open ?: return null
        if (!m.takesTap(clock()) || item !in m.entries.orEmpty()) return null
        menuFlow.value = MenuState.Closed
        when (item) {
            MenuItem.REACTIONS -> openWho(m.id)
            MenuItem.EDIT -> beginEdit(m.id)
            MenuItem.DELETE -> askDelete(m.id)
            MenuItem.FOLLOW, MenuItem.UNFOLLOW -> follow(m.row.tmid ?: m.id, m.id, item == MenuItem.FOLLOW)
            MenuItem.PIN, MenuItem.UNPIN -> flag { it.pinMessage(m.id, item == MenuItem.PIN) }
            MenuItem.STAR, MenuItem.UNSTAR -> flag { it.starMessage(m.id, item == MenuItem.STAR) }
            MenuItem.MARK_UNREAD -> markUnread(m.id)
            // The report sheet is the account's: the screen opens it ([ReportTarget]), as the page that picks a room and a new discussion's form.
            MenuItem.START_DISCUSSION, MenuItem.FORWARD, MenuItem.QUOTE, MenuItem.COPY_TEXT, MenuItem.SELECT_TEXT, MenuItem.COPY_LINK, MenuItem.REPLY_THREAD, MenuItem.REPORT, MenuItem.REPORT_USER -> Unit
        }
        return m
    }

    /** A tap on a quick reaction of the open menu ([reactions]: the row's chips now). */
    fun chooseQuick(emoji: String, reactions: List<ReactionStub>) {
        val m = menuFlow.value as? MenuState.Open ?: return
        if (!m.takesTap(clock()) || !m.quick) return
        menuFlow.value = MenuState.Closed
        react(m.id, QuickRules.row(listOf(emoji), reactions).first())
    }

    /** "More" in the quick row: the picker for the menu's message. */
    fun openPicker() {
        val m = menuFlow.value as? MenuState.Open ?: return
        if (!m.takesTap(clock()) || !m.quick) return
        menuFlow.value = MenuState.Closed
        pickerFlow.value = m.id
    }

    /** An emoji of the picker for message [id] ([reactions]: the row's chips now); the picker closes. */
    fun pick(id: String, emoji: String, reactions: List<ReactionStub>) {
        if (pickerFlow.value != id) return
        pickerFlow.value = null
        react(id, QuickRules.row(listOf(emoji), reactions).first())
    }

    fun dismissPicker() {
        pickerFlow.value = null
    }

    /** A tap on chip [chip] of message [id]: the user's reaction set or removed, by the chip's key. */
    fun tapChip(id: String, chip: ReactionStub) = react(id, chip.key, !chip.mine, QuickRules.bare(chip.emoji), chip)

    private fun react(id: String, q: QuickReaction) {
        val (reaction, on) = QuickRules.tap(q)
        react(id, reaction, on, QuickRules.bare(q.emoji), null)
    }

    private fun react(id: String, reaction: String, on: Boolean, glyph: String, chip: ReactionStub?) {
        val h = handle() ?: return
        val mark = BusyReaction(id, reaction, glyph)
        var taken = false
        busyFlow.update { set ->
            val clash = set.any { it.id == id && (it.key == reaction || it.glyph == glyph) } ||
                chip != null && ReactRules.busy(set, id, chip)
            if (clash) set else set.plus(mark).also { taken = true }
        }
        if (!taken) return
        scope.launch {
            try {
                h.react(id, reaction, on)
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                log("react failed: ${e.javaClass.simpleName}")
                sayFailed(e, ActionText.ofWrite(e, send()))
            } finally {
                busyFlow.update { it - mark }
            }
        }
    }

    /** Says that a write failed ([why]); an exception of a handle already released (the room was left) says nothing. */
    private fun sayFailed(e: Exception, why: LocalizedText) {
        if (e is FfiException || handle() != null) post(why)
    }

    /** Who reacted to message [id]: the sheet opens at once and fills with the facade's answer. */
    fun openWho(id: String) {
        val h = handle() ?: return
        whoFlow.value = WhoState.Loading(id)
        scope.launch {
            val next = try {
                WhoState.Ready(id, h.whoReacted(id))
            } catch (e: CancellationException) {
                throw e
            } catch (e: FfiException) {
                log("who reacted refused: ${e.javaClass.simpleName}")
                WhoState.Failed(id, ActionText.of(e, send()))
            } catch (e: Exception) {
                log("who reacted failed: ${e.javaClass.simpleName}")
                WhoState.Closed
            }
            whoFlow.update { if (it == WhoState.Loading(id)) next else it }
        }
    }

    fun dismissWho() {
        whoFlow.value = WhoState.Closed
    }

    /** The link of message [id] (what "Copy link" copies), or null with its sentence said. */
    suspend fun link(id: String): String? {
        val h = handle() ?: return null
        return try {
            h.messageLink(id)
        } catch (e: CancellationException) {
            throw e
        } catch (e: FfiException) {
            log("link refused: ${e.javaClass.simpleName}")
            post(ActionText.of(e, send()))
            null
        } catch (e: Exception) {
            log("link failed: ${e.javaClass.simpleName}")
            null
        }
    }

    /**
     * "Edit": the field takes the message's text (`edit_source`) once it comes; a refusal says
     * why and leaves the composer as it was. One at a time.
     */
    fun beginEdit(id: String) {
        val h = handle() ?: return
        synchronized(this) {
            if (editing) return
            editing = true
        }
        scope.launch {
            try {
                val source = h.editSource(id)
                composer.beginEdit(id, source, EditRules.excerpt(source))
            } catch (e: CancellationException) {
                throw e
            } catch (e: FfiException) {
                log("edit source refused: ${e.javaClass.simpleName}")
                post(ActionText.of(e, send()))
            } catch (e: Exception) {
                log("edit source failed: ${e.javaClass.simpleName}")
            } finally {
                synchronized(this@MessageActions) { editing = false }
            }
        }
    }

    /**
     * The send button while a message is edited: saves the field with `edit`. Saved (or
     * unchanged): the draft comes back. An emptied text asks to delete the message instead.
     * Anything else keeps the text and the edit, with why (also that it may have been saved: the
     * same text again is no second change). A text changed elsewhere since the edit began is
     * said and not replaced; the next save replaces it. Runs on [appScope]: the facade
     * finishes a save when the room is left meanwhile, and its answer still ends the edit.
     * [drawn]: what the pressed button was drawn for; false when nothing was begun, as while the
     * room's keys load ([EncryptionRules.held]).
     */
    fun save(drawn: ButtonDrawn = composer.state.value.button): Boolean {
        if (EncryptionRules.held(send())) return false
        val h = handle() ?: return false
        val out = composer.beginSave(drawn) ?: return false
        appScope.launch {
            try {
                h.edit(out.id, out.text, out.base)
                composer.editSaved(out)
            } catch (e: CancellationException) {
                composer.editRefused(out, null)
                throw e
            } catch (e: Exception) {
                log("edit failed: ${e.javaClass.simpleName}")
                if (e is FfiException.InvalidArgument && out.text.isBlank()) {
                    composer.editRefused(out, null)
                    deleteFlow.value = DeleteState(out.id, fromEdit = true)
                } else {
                    val changed = e is FfiException.Refused && e.refusal == Refusal.CHANGED_MEANWHILE
                    composer.editRefused(out, ActionText.ofWrite(e, send()), changedElsewhere = changed)
                }
            }
        }
        return true
    }

    /** The bar's cancel: the edit's text goes, the draft comes back. */
    fun cancelEdit() = composer.cancelEdit()

    /**
     * Follows ([on]) or unfollows thread [thread] through message [id] (the thread's own id or
     * one of its messages): no change before the snapshots show it, one call per thread at a
     * time ([following]); a failure is said ([ThreadRules.followFailed]).
     */
    fun follow(thread: String, id: String, on: Boolean) {
        val h = handle() ?: return
        var taken = false
        followingFlow.update { if (thread in it) it else it.plus(thread).also { taken = true } }
        if (!taken) return
        scope.launch {
            try {
                h.followThread(id, on)
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                log("follow failed: ${e.javaClass.simpleName}")
                sayFailed(e, ThreadRules.followFailed(e))
            } finally {
                followingFlow.update { it - thread }
            }
        }
    }

    /** Pins or stars a message ([call]), or takes that back: nothing shows before the server took it; a failure is said. */
    private fun flag(call: suspend (RoomHandle) -> Unit) {
        val h = handle() ?: return
        scope.launch {
            try {
                call(h)
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                log("mark failed: ${e.javaClass.simpleName}")
                sayFailed(e, ActionText.ofWrite(e, send()))
            }
        }
    }

    /**
     * Marks the room unread from message [id] on and leaves it ([leave]). The call starts here,
     * before the room's handle ends, and goes on without the room; a failure is said on
     * whatever screen shows by then, so its sentence names the action.
     */
    private fun markUnread(id: String) {
        val h = handle() ?: return
        appScope.launch(start = CoroutineStart.UNDISPATCHED) {
            try {
                h.markUnread(id)
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                log("mark unread failed: ${e.javaClass.simpleName}")
                tell(WriteRules.said(e, text("app.mark_unread_failed"), text("mobile.action.maybe_unread")))
            }
        }
        leave()
    }

    /** Chooses message [id] to be forwarded (`Room.forward_message`); false with its sentence said. */
    suspend fun chooseForward(id: String): Boolean {
        val h = handle() ?: return false
        return try {
            h.forwardMessage(id)
            true
        } catch (e: CancellationException) {
            throw e
        } catch (e: FfiException) {
            log("forward refused: ${e.javaClass.simpleName}")
            post(ActionText.of(e, send()))
            false
        } catch (e: Exception) {
            log("forward failed: ${e.javaClass.simpleName}")
            false
        }
    }

    /** "Delete" of the menu: asks first. */
    fun askDelete(id: String) {
        deleteFlow.value = DeleteState(id, fromEdit = false)
    }

    /**
     * The user confirmed the delete: busy until the facade answers; failed, its sentence in place.
     * A message that is gone (an earlier try happened after all, or someone else deleted it) ends
     * the question like a delete.
     */
    fun confirmDelete() {
        val h = handle() ?: return
        var asked: DeleteState? = null
        deleteFlow.update { d -> if (d == null || d.busy) d else d.copy(busy = true, error = null).also { asked = it } }
        val d = asked ?: return
        scope.launch {
            try {
                h.deleteMessage(d.id)
                composer.messageDeleted(d.id)
                deleteFlow.update { if (it?.id == d.id) null else it }
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                log("delete failed: ${e.javaClass.simpleName}")
                val why = ActionText.ofWrite(e, send())
                if (ActionText.gone(e)) {
                    composer.messageDeleted(d.id)
                    deleteFlow.update { if (it?.id == d.id) null else it }
                    post(why)
                    return@launch
                }
                deleteFlow.update { if (it?.id == d.id) it.copy(busy = false, error = why) else it }
            }
        }
    }

    /** The question is dismissed (not while the delete is under way). */
    fun dismissDelete() {
        deleteFlow.update { if (it?.busy == true) it else null }
    }

    /**
     * The user leaves the room: true when that waits for their answer about a changed edit
     * ([leaving]); false when they may go (an unchanged edit goes with the room).
     */
    fun holdLeave(): Boolean {
        if (!EditRules.asksBeforeLeaving(composer.state.value)) return false
        leavingFlow.value = true
        return true
    }

    /** The answer: the changes go (and the user leaves), or they stay. */
    fun answerLeave(discard: Boolean) {
        leavingFlow.value = false
        if (discard) composer.cancelEdit()
    }

    /** The room is left: everything open here closes. */
    fun close() {
        menuFlow.value = MenuState.Closed
        pickerFlow.value = null
        whoFlow.value = WhoState.Closed
        deleteFlow.value = null
        leavingFlow.value = false
    }
}
