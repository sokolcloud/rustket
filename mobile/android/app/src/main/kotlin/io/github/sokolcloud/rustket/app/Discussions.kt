package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.DiscussionDraft
import io.github.sokolcloud.rustket.ffi.DiscussionRow
import io.github.sokolcloud.rustket.ffi.DiscussionStub
import io.github.sokolcloud.rustket.ffi.DiscussionsPage
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.MessageBody
import io.github.sokolcloud.rustket.ffi.NewDiscussion
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.RoomKind
import io.github.sokolcloud.rustket.ffi.RoomsQuery
import io.github.sokolcloud.rustket.ffi.StartedDiscussion
import io.github.sokolcloud.rustket.ffi.TeamChannelRow
import io.github.sokolcloud.rustket.ffi.TeamChannelsPage
import io.github.sokolcloud.rustket.ffi.TextValue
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

/** A room's discussions ([Pager] of [DiscussionRow], by the name typed). */
typealias DiscussionsModel = Pager<DiscussionRow>

/** The rooms of a team ([Pager] of [TeamChannelRow], by the name typed). */
typealias TeamChannelsModel = Pager<TeamChannelRow>

/** The discussions of room [key] (`Room.discussions`), asked and paged as the room's files. */
fun Discussions(
    key: OpenRoom,
    scope: CoroutineScope,
    pauseMs: Long,
    load: suspend (RoomsQuery) -> DiscussionsPage,
    log: (String) -> Unit,
    front: Boolean = true,
): DiscussionsModel = Pager(
    key,
    scope,
    pauseMs,
    { text, _, offset -> load(RoomsQuery(text, offset)).let { PageOf(it.rows, it.nextOffset, it.total) } },
    { it.rid },
    log,
    front = front,
    fixed = true,
    failure = MessageListRules::failure,
)

/** The rooms of the team whose main room is [key] (`Room.team_channels`), asked and paged as the room's files. */
fun TeamChannels(
    key: OpenRoom,
    scope: CoroutineScope,
    pauseMs: Long,
    load: suspend (RoomsQuery) -> TeamChannelsPage,
    log: (String) -> Unit,
    front: Boolean = true,
): TeamChannelsModel = Pager(
    key,
    scope,
    pauseMs,
    { text, _, offset -> load(RoomsQuery(text, offset)).let { PageOf(it.rows, it.nextOffset, it.total) } },
    { it.rid },
    log,
    front = front,
    fixed = true,
    failure = MessageListRules::failure,
)

object DiscussionRules {
    /** The longest name the facade takes, in characters. */
    const val MAX_NAME = 256

    /** What a list with no row shows: none found for a text, or the room has none. */
    fun nothing(kind: PanelKind, s: PagedState<*>): LocalizedText = when {
        s.asked.isNotEmpty() -> text("directory.empty")
        kind == PanelKind.CHANNELS -> text("teams.no_rooms")
        else -> text("teams.no_discussions")
    }

    /** How many messages a discussion has, as the desktop's list says it. */
    fun messages(count: ULong): LocalizedText =
        if (count == 0uL) text("teams.discussion_empty") else text("teams.messages_count", "count" to count.toSafeLong())

    /** A discussion's time: the time alone on the day [today] is, else the date with it; none without a message. */
    fun time(messages: ULong, lastMs: Long?, formatted: (Long) -> String): String? = lastMs?.takeIf { messages > 0uL }?.let(formatted)

    /** The mark of a room the user is not in, as the desktop's lists. */
    fun notJoined(joined: Boolean): LocalizedText? = if (joined) null else text("teams.not_joined")

    /** What a discussion is called: its name, or the word for one whose name is empty. */
    fun title(name: String): LocalizedText? = if (name.isBlank()) text("teams.discussion") else null

    /** The name of the discussion that the line [body] announces; null when it says none. */
    fun named(body: MessageBody): String? {
        val line = (body as? MessageBody.System)?.text?.takeIf { it.key == "room_render.sys.discussion_created" } ?: return null
        return (line.args.firstOrNull { it.name == "name" }?.value as? TextValue.Text)?.value?.takeIf { it.isNotBlank() }
    }

    /** What a room of a team is drawn as. */
    fun kind(row: TeamChannelRow): RoomKind = if (row.private) RoomKind.Private else RoomKind.Channel

    /** The line of [row]'s members, when the server counted them. */
    fun members(row: TeamChannelRow): LocalizedText? = row.memberCount?.let { text("room_panel.members_count", "count" to it.toSafeLong()) }

    /** The line under a "discussion started" message; null for any other. */
    fun line(stub: DiscussionStub): LocalizedText = messages(stub.messages)

    /** The room a discussion belongs to, by name, or that the user is not in it. */
    fun parent(name: String?): LocalizedText? = if (name == null) text("teams.not_joined") else null

    /** The form's line of the room the discussion belongs to. */
    fun within(room: String): LocalizedText = text("mobile.discussion.within", "room" to room)

    /** Why the form offers no first message; null where it does. */
    fun noFirstMessage(d: DiscussionDraft): LocalizedText? = when {
        d.firstMessage -> null
        d.encrypted -> text("create_room.first_message_encrypted")
        else -> text("create_room.first_message_unknown")
    }

    /** Whether "Create" takes a tap. */
    fun canCreate(s: DiscussionState): Boolean = s.draft != null && !s.busy && s.created == null && s.name.isNotBlank()

    /**
     * The sentence of a creation that failed. One that may have been carried out all the same says
     * so: the same form's next call looks for it first (`Room.create_discussion`); from a form
     * [left] there is none, a new form's may start a second one.
     */
    fun failure(e: Exception, left: Boolean = false): LocalizedText {
        val maybe = text(if (left) "mobile.discussion.maybe_started_left" else "mobile.discussion.maybe_started")
        if (e !is FfiException) return maybe
        val info = ErrorText.info(e)
        return when (val kind = info.kind) {
            is ErrorKind.Refused -> if (kind.refusal == Refusal.NOT_ALLOWED) text("create_room.parent_not_allowed") else ErrorText.refusal(kind.refusal, null)
            ErrorKind.NotConnected -> text("mobile.admin.not_connected")
            is ErrorKind.MessageTooLong -> text("room_composer.too_long", "count" to kind.max.toLong())
            // The room was encrypted while the form was open.
            ErrorKind.EncryptionRequired -> text("create_room.first_message_encrypted")
            else -> if (DetailsRules.unknownOutcome(e)) maybe else ErrorText.room(info)
        }
    }

    /** Why the form could not be filled in: a read, which changes nothing. */
    fun readFailure(e: FfiException): LocalizedText = if (e is FfiException.Refused) failure(e) else ErrorText.room(ErrorText.info(e))

    /** Who of [chosen] is not in the discussion that was there already ([names]: user names); null for nobody. */
    fun notAdded(names: List<String>, chosen: List<Chosen>): LocalizedText? {
        if (names.isEmpty()) return null
        val titles = names.map { n -> chosen.firstOrNull { it.username == n }?.title?.takeIf { it.isNotBlank() } ?: n }
        return text("mobile.discussion.not_added", "names" to titles.joinToString(", "))
    }
}

/** What the person has in the form of a new discussion: what survives a rotation and a process death. */
data class DiscussionFields(
    val name: String,
    val members: List<Chosen> = emptyList(),
    val first: String = "",
    /** A call may have started it already: the next one looks for it first. Not in the activity's saved state. */
    val unsure: Boolean = false,
    /** The name is the person's, not the one the draft proposed. */
    val named: Boolean = true,
) : FormWords {
    override val length: Int get() = name.length + first.length + members.sumOf { it.username.length + it.title.length }

    // The user's words are never written out.
    override fun toString(): String = "DiscussionFields(name=${name.length}, members=${members.size}, first=${first.length})"
}

/**
 * The form of a new discussion: [draft] what the facade fills it in with (null before it answered,
 * also while the account is not loaded yet; [draftError] why it did not, with Retry), the [name] and the [first] message as they stand,
 * [busy] while the call runs, [error] its failure ([tries] counts the answers, so that the same
 * sentence is said again), [created] the discussion's room once it is there, [asking] whether the
 * person's words are to go.
 */
data class DiscussionState(
    val draft: DiscussionDraft? = null,
    val draftError: LocalizedText? = null,
    val name: String = "",
    val first: String = "",
    val busy: Boolean = false,
    val error: LocalizedText? = null,
    val tries: Int = 0,
    val created: String? = null,
    val asking: Boolean = false,
) {
    override fun toString(): String =
        "DiscussionState(draft=${draft != null}, draftError=${draftError != null}, name=${name.length}, first=${first.length}, busy=$busy, error=${error != null}, created=${created != null})"
}

/**
 * "Start a discussion" in room [key], from its message [from] or from none ([PanelKind.START_DISCUSSION]).
 * [read] (`Room.discussion_draft`) fills the name in, unless the person's own fields come back
 * ([start]); a form restored before its account is loaded waits for it ([loaded]) and asks again. "Create" sends once per tap ([make], `Room.create_discussion`), in [actionScope] (the
 * app's): leaving the form does not stop it, and a failure is then said by [post]. The first
 * message goes only where the draft offers one, and so is one of a form that is not [seen] (behind
 * its room, under another one). [started] gets the new room and its name while the form is open; [changed] after every answer that may have made one. Words the discussion does not
 * have (it was there already, or the server refused them) go to [keep], also from a form left
 * or not seen (`left`: nobody opens it now, and [post] says so), and who was not added is said by [post]. [made]
 * gets what the form held once the discussion is there.
 */
class DiscussionForm(
    val key: OpenRoom,
    val from: String?,
    private val scope: CoroutineScope,
    val members: PeoplePicker,
    private val read: suspend () -> DiscussionDraft,
    private val loaded: suspend () -> Unit,
    private val make: suspend (NewDiscussion) -> StartedDiscussion,
    private val log: (String) -> Unit,
    private val actionScope: CoroutineScope,
    private val post: (LocalizedText) -> Unit,
    private val keep: (rid: String, words: String, left: Boolean) -> Unit,
    private val started: (rid: String, name: String) -> Unit,
    private val changed: () -> Unit,
    start: DiscussionFields? = null,
    private val made: (DiscussionFields?) -> Unit = {},
    private val seen: () -> Boolean = { true },
) : FormModel {
    private val lock = Any()
    private var closed = false
    private var readJob: Job? = null
    /** A call may have started the discussion: the ones after it ask for it again, whatever came between. */
    private var unsure = start?.unsure == true
    /** The person threw the words away, or they went with the account. */
    private var dropped = false
    /** The person's own name is in the field: a draft does not replace it. */
    private var touched = start?.named == true
    private val restored = start != null
    private val stateFlow = MutableStateFlow(
        DiscussionState(
            name = TextLimits.cut(start?.name.orEmpty(), DiscussionRules.MAX_NAME),
            first = TextLimits.cut(start?.first.orEmpty(), DraftRules.MAX_SAVED),
        ),
    )

    val state: StateFlow<DiscussionState> = stateFlow.asStateFlow()

    init {
        load()
    }

    /** Asks what the form starts with (again: its Retry). */
    fun load(): Unit = synchronized(lock) {
        if (closed || readJob?.isActive == true) return
        stateFlow.update { it.copy(draftError = null) }
        readJob = scope.launch {
            val answer = try {
                Result.success(readLoaded())
            } catch (e: CancellationException) {
                throw e
            } catch (e: FfiException) {
                log("discussion draft failed: ${e.javaClass.simpleName}")
                Result.failure(e)
            }
            synchronized(lock) {
                // Over before its end shows: a Retry on it asks again.
                readJob = null
                answer.fold(
                    onSuccess = { d ->
                        stateFlow.update { it.copy(draft = d, name = if (touched) it.name else TextLimits.cut(d.name, DiscussionRules.MAX_NAME)) }
                    },
                    onFailure = { e -> stateFlow.update { it.copy(draftError = DiscussionRules.readFailure(e as FfiException)) } },
                )
            }
        }
    }

    /** The form came to the front: a read that failed behind another room, whose messages were not there yet, is done again. */
    fun toFront() {
        if (stateFlow.value.draftError != null) load()
    }

    /** [read], asked again while the account is not loaded. */
    private suspend fun readLoaded(): DiscussionDraft {
        while (true) {
            try {
                return read()
            } catch (_: FfiException.NotConnected) {
                loaded()
                // What says that it is loaded may be a moment ahead or behind.
                delay(AGAIN_MS)
            }
        }
    }

    /** The name field holds [input], kept within [DiscussionRules.MAX_NAME]. */
    fun name(input: String): Unit = synchronized(lock) {
        touched = true
        stateFlow.update { it.copy(name = TextLimits.fit(it.name, input, DiscussionRules.MAX_NAME)) }
    }

    /** The first message's field holds [input], within what the saved state keeps. */
    fun first(input: String) = stateFlow.update { it.copy(first = TextLimits.fit(it.first, input, DraftRules.MAX_SAVED)) }

    /** The fields for the activity's saved state; a first message only where one may be written. */
    fun fields(): DiscussionFields? {
        val s = stateFlow.value
        if (s.draft == null && !restored && !synchronized(lock) { touched }) return null
        return DiscussionFields(
            s.name,
            members.chosen.value,
            if (s.draft?.firstMessage == false) "" else s.first,
            // A form left during its call does not learn its end.
            unsure = synchronized(lock) { unsure } || s.busy,
            named = synchronized(lock) { touched },
        )
    }

    override fun unsaved(): DiscussionFields? = synchronized(lock) {
        val s = stateFlow.value
        if (dropped || s.created != null) return null
        // The name the draft proposes is not the person's.
        val named = touched && s.name.isNotBlank() && s.name != s.draft?.let { TextLimits.cut(it.name, DiscussionRules.MAX_NAME) }
        fields()?.takeIf { named || it.first.isNotBlank() || it.members.isNotEmpty() }
    }

    /** With words of the person's: asks whether they go. Not while the call runs, which goes on without the form. */
    override fun holdLeave(): Boolean = synchronized(lock) {
        if (stateFlow.value.busy || unsaved() == null) return false
        stateFlow.update { it.copy(asking = true) }
        true
    }

    override fun answerDiscard(discard: Boolean): Boolean = synchronized(lock) {
        if (!stateFlow.value.asking) return false
        stateFlow.update { it.copy(asking = false) }
        if (discard) dropped = true
        discard
    }

    override fun dropWords(): Unit = synchronized(lock) { dropped = true }

    /** "Create": once per tap; nothing while a call runs or a discussion was made. */
    fun create() {
        val chosen = members.chosen.value
        val new = synchronized(lock) {
            val s = stateFlow.value
            if (closed || !DiscussionRules.canCreate(s)) return
            // The name sent is the person's word.
            touched = true
            stateFlow.value = s.copy(busy = true, error = null)
            NewDiscussion(from, s.name.trim(), chosen.map { it.username }, s.first.takeIf { s.draft?.firstMessage == true && it.isNotBlank() }, again = unsure)
        }
        actionScope.launch {
            val answer = try {
                Result.success(make(new))
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                Result.failure(e)
            }
            val made = answer.getOrNull()
            val rid = made?.rid
            val e = answer.exceptionOrNull() as Exception?
            if (e != null) log("start discussion failed: ${e.javaClass.simpleName}")
            val left = synchronized(lock) {
                unsure = e != null && (unsure || DetailsRules.unknownOutcome(e))
                // Busy until the form gives way to the new room.
                stateFlow.update {
                    if (rid != null) it.copy(created = rid) else it.copy(busy = false, error = e?.let(DiscussionRules::failure), tries = it.tries + 1)
                }
                closed
            }
            val open = !left && seen()
            if (rid != null) this@DiscussionForm.made(fields())
            // Before the discussion opens: its composer shows them.
            made?.unsent?.let {
                keep(made.rid, it, !open)
                if (!open) post(text("mobile.discussion.first_unsent"))
            }
            made?.let { DiscussionRules.notAdded(it.notAdded, chosen) }?.let(post)
            if (rid != null || e != null && DetailsRules.unknownOutcome(e)) changed()
            when {
                rid != null -> if (!left) started(rid, new.name)
                else -> {
                    if (!left && e is FfiException.EncryptionRequired) load()
                    if (!open) e?.let { post(DiscussionRules.failure(it, left = true)) }
                }
            }
        }
    }

    override fun close() = synchronized(lock) {
        closed = true
        members.close()
        scope.cancel()
    }

    override fun toString(): String = "DiscussionForm(${state.value})"

    private companion object {
        const val AGAIN_MS = 250L
    }
}
