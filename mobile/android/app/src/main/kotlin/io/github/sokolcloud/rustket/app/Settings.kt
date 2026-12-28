package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.RoomSettings
import io.github.sokolcloud.rustket.ffi.RoomSettingsChanges
import io.github.sokolcloud.rustket.ffi.SettingLocks
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

/**
 * A room's settings as the form holds them: the record's values ([of]) or the user's. Texts are
 * kept exactly as given: never trimmed, collapsed or otherwise reworked.
 */
data class SettingsValues(
    val name: String,
    val topic: String,
    val announcement: String,
    val description: String,
    val private: Boolean,
    val readOnly: Boolean,
    val reactWhenReadOnly: Boolean,
    val hideSystemMessages: Boolean,
) {
    // A room's texts are never written out.
    override fun toString(): String =
        "SettingsValues(name=${name.length}, topic=${topic.length}, announcement=${announcement.length}, description=${description.length}, " +
            "private=$private, readOnly=$readOnly, reactWhenReadOnly=$reactWhenReadOnly, hideSystemMessages=$hideSystemMessages)"

    companion object {
        fun of(r: RoomSettings): SettingsValues =
            SettingsValues(r.name, r.topic, r.announcement, r.description, r.private, r.readOnly, r.reactWhenReadOnly, r.hideSystemMessages)
    }
}

/**
 * The fields the user changed, each with the user's value (null: as the room has it): what Save
 * sends and what the activity's saved state keeps (the form's own field texts, nothing else).
 */
data class SettingsEdits(
    val name: String? = null,
    val topic: String? = null,
    val announcement: String? = null,
    val description: String? = null,
    val private: Boolean? = null,
    val readOnly: Boolean? = null,
    val reactWhenReadOnly: Boolean? = null,
    val hideSystemMessages: Boolean? = null,
) : FormWords {
    override val length: Int get() = listOfNotNull(name, topic, announcement, description).sumOf { it.length }

    val isEmpty: Boolean
        get() = name == null && topic == null && announcement == null && description == null &&
            private == null && readOnly == null && reactWhenReadOnly == null && hideSystemMessages == null

    // Which fields, never their texts.
    override fun toString(): String =
        "SettingsEdits(name=${name != null}, topic=${topic != null}, announcement=${announcement != null}, description=${description != null}, " +
            "private=${private != null}, readOnly=${readOnly != null}, reactWhenReadOnly=${reactWhenReadOnly != null}, hideSystemMessages=${hideSystemMessages != null})"
}

/** What the form asks before it goes on. */
enum class SettingsAsk {
    /** Save makes the room private. */
    MAKE_PRIVATE,

    /** Save makes the room public. */
    MAKE_PUBLIC,

    /** Back with unsaved edits: "Discard changes?". */
    DISCARD,
}

/** How a save ended, for the form: [line] its sentence, under the name field when [underName]. */
data class SaveOutcome(val kind: Kind, val line: LocalizedText, val underName: Boolean = false) {
    enum class Kind {
        /** The facade saved it. */
        SAVED,

        /** Nothing was changed: a refusal (also of the name), not connected, a closed room. */
        NOT_SAVED,

        /** It may have been saved (the answer was lost). */
        UNKNOWN,
    }
}

/**
 * The form's state: [record] the settings as `Room.settings` last answered (null before the
 * first answer), [values] the form's fields (the record with the user's edits), [loadError] the
 * first reading's failure (with Retry), [busy] while a save runs (and its record is read again),
 * [line] the last outcome's sentence ([lineError]: a refusal or failure), [nameLine] a refusal of
 * the name under its field and above Save ([SettingsRules.aboveSave]), [partlySaved] a refused save that saved some of the fields all the
 * same ("Some of your changes were saved.", beside the refusal), [asking] a question on screen, [saved] once a save answered `Ok`
 * (the screen closes), [generation] bumped whenever [values] change other than by typing (the
 * fields take them).
 */
data class SettingsState(
    val record: RoomSettings? = null,
    val values: SettingsValues? = null,
    val loadError: LocalizedText? = null,
    val busy: Boolean = false,
    val line: LocalizedText? = null,
    val lineError: Boolean = false,
    val nameLine: LocalizedText? = null,
    val partlySaved: Boolean = false,
    val asking: SettingsAsk? = null,
    val saved: Boolean = false,
    val generation: Int = 0,
) {
    /** What differs from the record. */
    val edits: SettingsEdits
        get() = if (record == null || values == null) SettingsEdits() else SettingsRules.edits(record, values)

    // The record's and the user's texts are never written out.
    override fun toString(): String =
        "SettingsState(record=${record != null}, values=$values, loadError=${loadError != null}, busy=$busy, line=${line != null}, " +
            "nameLine=${nameLine != null}, partlySaved=$partlySaved, asking=$asking, saved=$saved, generation=$generation)"
}

object SettingsRules {
    /** The longest name the facade takes (characters): a longer one is not typed. */
    const val MAX_NAME = 300

    /** The longest topic, announcement or description the facade takes (characters). */
    const val MAX_TEXT = 2_000

    /**
     * The fields of [values] that differ from [record], each with the user's value, compared
     * exactly (a space or a line break is a difference). A locked field is never among them.
     */
    fun edits(record: RoomSettings, values: SettingsValues): SettingsEdits {
        val l = record.locks
        return SettingsEdits(
            name = values.name.takeIf { !l.name && it != record.name },
            topic = values.topic.takeIf { !l.topic && it != record.topic },
            announcement = values.announcement.takeIf { !l.announcement && it != record.announcement },
            description = values.description.takeIf { !l.description && it != record.description },
            private = values.private.takeIf { !l.private && it != record.private },
            readOnly = values.readOnly.takeIf { !l.readOnly && it != record.readOnly },
            reactWhenReadOnly = values.reactWhenReadOnly.takeIf { !l.reactWhenReadOnly && it != record.reactWhenReadOnly },
            hideSystemMessages = values.hideSystemMessages.takeIf { !l.hideSystemMessages && it != record.hideSystemMessages },
        )
    }

    /** What `Room.save_settings` gets: exactly the edits, texts as the user left them. */
    fun changes(e: SettingsEdits): RoomSettingsChanges =
        RoomSettingsChanges(e.name, e.topic, e.announcement, e.description, e.private, e.readOnly, e.reactWhenReadOnly, e.hideSystemMessages)

    /** [record] with [edits] over it; a locked field shows the record's value. */
    fun apply(record: RoomSettings, edits: SettingsEdits): SettingsValues {
        val l = record.locks
        fun <T> pick(locked: Boolean, mine: T?, theirs: T): T = if (locked || mine == null) theirs else mine
        return SettingsValues(
            pick(l.name, edits.name, record.name),
            pick(l.topic, edits.topic, record.topic),
            pick(l.announcement, edits.announcement, record.announcement),
            pick(l.description, edits.description, record.description),
            pick(l.private, edits.private, record.private),
            pick(l.readOnly, edits.readOnly, record.readOnly),
            pick(l.reactWhenReadOnly, edits.reactWhenReadOnly, record.reactWhenReadOnly),
            pick(l.hideSystemMessages, edits.hideSystemMessages, record.hideSystemMessages),
        )
    }

    /**
     * The form after a save, from the record read again ([now]): `Ok` takes the record; otherwise
     * each field the user had changed against [before] keeps the user's value, the others show
     * what the room holds now (a refused save of several fields may have saved some).
     */
    fun rebuild(before: RoomSettings, user: SettingsValues, now: RoomSettings, saved: Boolean): SettingsValues =
        if (saved) SettingsValues.of(now) else apply(now, edits(before, user))

    /**
     * Whether a refused save saved some fields all the same (the server stops at the field it
     * refuses, after those before it): a field that differed when it was [sent] no longer differs
     * in the form rebuilt from the record read again ([after]).
     */
    fun partlySaved(sent: SettingsEdits, after: SettingsEdits): Boolean =
        (sent.name != null && after.name == null) ||
            (sent.topic != null && after.topic == null) ||
            (sent.announcement != null && after.announcement == null) ||
            (sent.description != null && after.description == null) ||
            (sent.private != null && after.private == null) ||
            (sent.readOnly != null && after.readOnly == null) ||
            (sent.reactWhenReadOnly != null && after.reactWhenReadOnly == null) ||
            (sent.hideSystemMessages != null && after.hideSystemMessages == null)

    /** Save takes a tap while something differs and nothing runs or waits for an answer. */
    fun canSave(s: SettingsState): Boolean = !s.busy && !s.saved && s.asking == null && !s.edits.isEmpty

    /** Whether Save is on: also under a question it asked (the tap is refused then), so that it keeps the keyboard's focus. */
    fun offersSave(s: SettingsState): Boolean = canSave(s.copy(asking = null))

    /** How the last save ended, right above Save, where it was tapped: also a refusal of the name, whose field may be off screen. */
    fun aboveSave(s: SettingsState): CardLine? =
        s.nameLine?.let { CardLine(it, error = true) } ?: s.line?.let { CardLine(it, s.lineError) }

    /** The question before a save of [edits]: a type change asks first. */
    fun ask(edits: SettingsEdits): SettingsAsk? = when (edits.private) {
        true -> SettingsAsk.MAKE_PRIVATE
        false -> SettingsAsk.MAKE_PUBLIC
        null -> null
    }

    /** Whether "Allow reactions when read-only" is shown: only while read-only is on (the desktop's). */
    fun reactShown(v: SettingsValues): Boolean = v.readOnly

    /** Whether the field is locked. */
    fun locked(l: SettingLocks, field: SettingField): Boolean = when (field) {
        SettingField.NAME -> l.name
        SettingField.TOPIC -> l.topic
        SettingField.ANNOUNCEMENT -> l.announcement
        SettingField.DESCRIPTION -> l.description
        SettingField.PRIVATE -> l.private
        SettingField.READ_ONLY -> l.readOnly
        SettingField.REACT_WHEN_READ_ONLY -> l.reactWhenReadOnly
        SettingField.HIDE_SYSTEM_MESSAGES -> l.hideSystemMessages
    }

    /**
     * How a save of [sent] ended ([error] null: `Ok`). A refusal and `NotConnected` changed nothing
     * (a refused save of several fields may have saved some: the record read again shows it);
     * after a rate limit, the network, a time-out, the server's error or an internal one it may
     * have been saved (docs/mobile.md, "A room's settings").
     */
    fun outcome(sent: SettingsEdits, error: Throwable?): SaveOutcome {
        if (error == null) return SaveOutcome(SaveOutcome.Kind.SAVED, text("room_panel.room_saved"))
        val kind = (error as? FfiException)?.let { ErrorText.info(it).kind }
        val notSaved = SaveOutcome.Kind.NOT_SAVED
        return when {
            kind is ErrorKind.Refused -> when (kind.refusal) {
                Refusal.NAME_TAKEN -> SaveOutcome(notSaved, text("room_panel.err_duplicate_name"), underName = sent.name != null)
                Refusal.NAME_INVALID -> SaveOutcome(notSaved, text("room_panel.err_invalid_name"), underName = sent.name != null)
                else -> SaveOutcome(notSaved, ErrorText.refusal(kind.refusal, null))
            }
            // The facade's checks of a name (empty, white space where the server takes none).
            kind == ErrorKind.InvalidArgument ->
                if (sent.name != null) SaveOutcome(notSaved, text("room_panel.err_invalid_name"), underName = true) else SaveOutcome(notSaved, text("mobile.error.internal"))
            kind == ErrorKind.NotConnected -> SaveOutcome(notSaved, text("mobile.admin.not_connected"))
            kind == ErrorKind.UnknownRoom -> SaveOutcome(notSaved, text("mobile.room.closed_gone"))
            kind == ErrorKind.CleartextNotAllowed -> SaveOutcome(notSaved, text("mobile.add_server.https_only"))
            kind == ErrorKind.NotSignedIn -> SaveOutcome(notSaved, ErrorText.room(error as FfiException))
            else -> SaveOutcome(SaveOutcome.Kind.UNKNOWN, text("mobile.settings.maybe_saved"))
        }
    }
}

/** The form's fields, in the screen's order. */
enum class SettingField { NAME, TOPIC, ANNOUNCEMENT, DESCRIPTION, PRIVATE, READ_ONLY, REACT_WHEN_READ_ONLY, HIDE_SYSTEM_MESSAGES }

/**
 * The settings form of room [key] ([PanelKind.EDIT]). [read] (`Room.settings`, waiting for the
 * room's handle) fills it when it starts, with the user's [start] edits over the record (a form
 * restored after a process death: nothing is sent by itself). Save sends what differs, once per
 * tap, after a question when it changes the room's type; the call ([save], on the room's handle
 * as it is at the tap) runs in [actionScope] (the app's), so the screen closing does not stop it;
 * then the record is read again ([readNow]) and the form rebuilt from it by one rule
 * ([SettingsRules.rebuild]). When the form is gone by then, [post] says how it ended.
 */
class RoomSettingsForm(
    val key: OpenRoom,
    private val scope: CoroutineScope,
    private val read: suspend () -> RoomSettings,
    private val readNow: suspend () -> RoomSettings,
    private val save: suspend (RoomSettingsChanges) -> Unit,
    private val log: (String) -> Unit,
    private val actionScope: CoroutineScope = scope,
    private val post: (LocalizedText) -> Unit = {},
    private val start: SettingsEdits = SettingsEdits(),
    /** Whether the form is on screen: a failure of one that is not is a notice too. */
    private val seen: () -> Boolean = { true },
    /** The save of a form left meanwhile went through: what it sent. */
    private val savedLeft: (SettingsEdits) -> Unit = {},
) : FormModel {
    private val lock = Any()
    private val stateFlow = MutableStateFlow(SettingsState())
    private var loadJob: Job? = null
    private var closed = false
    private var dropped = false

    val state: StateFlow<SettingsState> = stateFlow.asStateFlow()

    init {
        load()
    }

    /** Reads the record (the start, Retry after a failure); the user's edits stay over it. */
    fun load() = synchronized(lock) {
        val s = stateFlow.value
        if (s.busy || s.record != null) return
        stateFlow.value = s.copy(loadError = null)
        loadJob?.cancel()
        loadJob = scope.launch {
            val answer = try {
                Result.success(read())
            } catch (e: CancellationException) {
                throw e
            } catch (e: FfiException) {
                Result.failure(e)
            }
            synchronized(lock) {
                answer.fold(
                    onSuccess = { r ->
                        stateFlow.update { it.copy(record = r, values = SettingsRules.apply(r, start), loadError = null, generation = it.generation + 1) }
                    },
                    onFailure = { e ->
                        log("room settings failed: ${e.javaClass.simpleName}")
                        stateFlow.update { it.copy(loadError = ErrorText.room(e as FfiException)) }
                    },
                )
            }
        }
    }

    /** A field changed by the user; nothing while the form is busy, not read yet or the field locked. */
    private fun edit(field: SettingField, change: (SettingsValues) -> SettingsValues) = synchronized(lock) {
        val s = stateFlow.value
        val r = s.record ?: return
        val v = s.values ?: return
        if (s.busy || s.saved || SettingsRules.locked(r.locks, field)) return
        val next = change(v)
        if (next == v) return
        stateFlow.value = s.copy(values = next, nameLine = if (field == SettingField.NAME) null else s.nameLine)
    }

    fun name(input: String) = edit(SettingField.NAME) { it.copy(name = TextLimits.fit(it.name, input, SettingsRules.MAX_NAME)) }

    fun topic(input: String) = edit(SettingField.TOPIC) { it.copy(topic = TextLimits.fit(it.topic, input, SettingsRules.MAX_TEXT)) }

    fun announcement(input: String) = edit(SettingField.ANNOUNCEMENT) { it.copy(announcement = TextLimits.fit(it.announcement, input, SettingsRules.MAX_TEXT)) }

    fun description(input: String) = edit(SettingField.DESCRIPTION) { it.copy(description = TextLimits.fit(it.description, input, SettingsRules.MAX_TEXT)) }

    fun private(on: Boolean) = edit(SettingField.PRIVATE) { it.copy(private = on) }

    fun readOnly(on: Boolean) = edit(SettingField.READ_ONLY) { it.copy(readOnly = on) }

    fun reactWhenReadOnly(on: Boolean) = edit(SettingField.REACT_WHEN_READ_ONLY) { it.copy(reactWhenReadOnly = on) }

    fun hideSystemMessages(on: Boolean) = edit(SettingField.HIDE_SYSTEM_MESSAGES) { it.copy(hideSystemMessages = on) }

    /** Save: a type change asks first ([confirm]); otherwise sends what differs at once. */
    fun save() = synchronized(lock) {
        val s = stateFlow.value
        if (!SettingsRules.canSave(s)) return
        val ask = SettingsRules.ask(s.edits)
        if (ask != null) stateFlow.value = s.copy(asking = ask) else send()
    }

    /** The answer to the type change's question: sent on yes, the form as it was on no. */
    fun confirm(yes: Boolean) = synchronized(lock) {
        val s = stateFlow.value
        if (s.asking != SettingsAsk.MAKE_PRIVATE && s.asking != SettingsAsk.MAKE_PUBLIC) return
        stateFlow.value = s.copy(asking = null)
        if (yes) send()
    }

    /** Under [lock]: sends the edits once; the outcome rebuilds the form from the record read again. */
    private fun send() {
        val s = stateFlow.value
        val before = s.record ?: return
        val user = s.values ?: return
        val sent = s.edits
        if (s.busy || sent.isEmpty) return
        stateFlow.value = s.copy(busy = true, line = null, lineError = false, nameLine = null, partlySaved = false)
        actionScope.launch {
            val error = try {
                save(SettingsRules.changes(sent))
                null
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                e
            }
            val outcome = SettingsRules.outcome(sent, error)
            if (error != null) log("save room settings failed: ${error.javaClass.simpleName}")
            // Afterwards, always, the record as the account holds it now (a refused save of several
            // fields may have saved some); unless the form is gone.
            val now = if (synchronized(lock) { closed }) {
                null
            } else {
                try {
                    readNow()
                } catch (e: CancellationException) {
                    throw e
                } catch (e: Exception) {
                    log("room settings failed: ${e.javaClass.simpleName}")
                    null
                }
            }
            val left = synchronized(lock) {
                if (closed) return@synchronized true
                val saved = outcome.kind == SaveOutcome.Kind.SAVED
                stateFlow.update {
                    val record = now ?: before
                    val values = SettingsRules.rebuild(before, user, record, saved)
                    // Only a refusal: the server went through the fields up to the one it refused.
                    val refused = (error as? FfiException)?.let { e -> ErrorText.info(e).kind is ErrorKind.Refused } == true
                    it.copy(
                        record = record,
                        values = values,
                        busy = false,
                        saved = saved,
                        line = outcome.line.takeIf { _ -> !outcome.underName },
                        lineError = !saved,
                        nameLine = outcome.line.takeIf { _ -> outcome.underName },
                        partlySaved = refused && now != null && SettingsRules.partlySaved(sent, SettingsRules.edits(record, values)),
                        generation = it.generation + 1,
                    )
                }
                false
            }
            if (left && outcome.kind == SaveOutcome.Kind.SAVED) savedLeft(sent)
            // `Ok` closes the form: its sentence is a notice; so is every outcome of a form nobody sees.
            if (left || !seen() || outcome.kind == SaveOutcome.Kind.SAVED) post(outcome.line)
        }
    }

    /**
     * The user leaves the form: true when it stays (a save runs: its edits are not lost; or unsaved
     * edits: "Discard changes?" is asked); false when it may close.
     */
    override fun holdLeave(): Boolean = synchronized(lock) {
        val s = stateFlow.value
        when {
            s.busy -> true
            unsaved() == null -> false
            else -> {
                stateFlow.value = s.copy(asking = SettingsAsk.DISCARD)
                true
            }
        }
    }

    /** The unsaved edits (of a form not read yet: the ones it started with), also while a save has them: it may fail. */
    override fun unsaved(): SettingsEdits? = synchronized(lock) {
        val s = stateFlow.value
        if (dropped || s.saved) null else edits().takeUnless { it.isEmpty }
    }

    override fun dropWords(): Unit = synchronized(lock) { dropped = true }

    /** The answer to "Discard changes?": true when the form is to close now. */
    override fun answerDiscard(discard: Boolean): Boolean = synchronized(lock) {
        val s = stateFlow.value
        if (s.asking != SettingsAsk.DISCARD) return false
        if (!discard || s.busy) {
            stateFlow.value = s.copy(asking = null)
            return false
        }
        dropped = true
        val r = s.record
        stateFlow.value = s.copy(asking = null, values = r?.let(SettingsValues::of) ?: s.values, generation = s.generation + 1)
        true
    }

    /** The user's edits for the activity's saved state: the form's own field texts, nothing else. */
    fun edits(): SettingsEdits {
        val s = stateFlow.value
        // Not read yet (restored, its record not back): the edits it started with.
        return if (s.record == null) start else s.edits
    }

    override fun close() = synchronized(lock) {
        closed = true
        scope.cancel()
    }

    override fun toString(): String = "RoomSettingsForm(${stateFlow.value})"
}
