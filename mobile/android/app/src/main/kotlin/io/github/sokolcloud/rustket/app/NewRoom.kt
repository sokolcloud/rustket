package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.Abilities
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.FindResults
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.NameCheck
import io.github.sokolcloud.rustket.ffi.NewRoom
import io.github.sokolcloud.rustket.ffi.PresenceStatus
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.RoomKind
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.flowOf
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

/** What the "new" button starts. */
enum class NewKind { DIRECT, CHANNEL, PRIVATE }

/** The "new direct message" screen or the form of a new channel or private group, of account [serverId]. */
data class OpenNew(val serverId: String, val kind: NewKind)

/** A person chosen in the people picker: [title] is what the chip shows. */
data class Chosen(val username: String, val title: String)

object NewRules {
    /** Others in one direct message: the facade's default (`DirectMesssage_maxUsers` less the user). */
    const val MAX_DIRECT = 7

    /** Members of a new room the facade takes. */
    const val MAX_MEMBERS = 100

    /** The entries the user's abilities allow, in the sheet's order. */
    fun entries(a: Abilities): List<NewKind> = buildList {
        if (a.createDirect) add(NewKind.DIRECT)
        if (a.createChannel) add(NewKind.CHANNEL)
        if (a.createPrivate) add(NewKind.PRIVATE)
    }

    /** Whether the "new" button is drawn. */
    fun offered(a: Abilities): Boolean = entries(a).isNotEmpty()

    fun title(kind: NewKind): LocalizedText = when (kind) {
        NewKind.DIRECT -> text("mobile.new.direct")
        NewKind.CHANNEL -> text("mobile.new.channel")
        NewKind.PRIVATE -> text("mobile.new.group")
    }

    fun help(kind: NewKind): LocalizedText = when (kind) {
        NewKind.DIRECT -> text("create_room.help_dm")
        NewKind.CHANNEL -> text("create_room.help_channel")
        NewKind.PRIVATE -> text("create_room.help_group")
    }

    /** How many people the picker of [kind] takes. */
    fun limit(kind: NewKind): Int = if (kind == NewKind.DIRECT) MAX_DIRECT else MAX_MEMBERS

    /**
     * The search text for the picker's field: `@` first asks the facade for people and direct
     * messages only (the guide's people scope); a blank field asks nothing.
     */
    fun query(typed: String): String {
        val t = typed.trim().removePrefix("@").trim()
        return if (t.isEmpty()) "" else "@$t"
    }

    /** What Start opens: one person's direct room, or a group direct message; nothing without a person. */
    fun directTarget(chosen: List<Chosen>): AppTarget? = when (chosen.size) {
        0 -> null
        1 -> AppTarget.User(chosen[0].username)
        else -> AppTarget.Users(chosen.map { it.username })
    }

    /** The "Opening…" title of a direct message: the first person, and "+N" for the others (no list separator to get wrong). */
    fun directTitle(chosen: List<Chosen>): String = when (chosen.size) {
        0 -> ""
        1 -> chosen[0].title
        else -> "${chosen[0].title} +${chosen.size - 1}"
    }

    /** The longest text the picker's field takes: its `@` query stays within the facade's [FindRules.MAX_TEXT]. */
    const val MAX_PICKER_TEXT = FindRules.MAX_TEXT - 1

    /** Whether [username] is the signed-in user's own ([me]); user names compare without case, as the server's. */
    fun isMe(username: String, me: String?): Boolean = me != null && username.equals(me, ignoreCase = true)
}

/** A person the picker offers. */
data class PickRow(val person: Chosen, val avatarUrl: String, val status: PresenceStatus?, val chosen: Boolean)

/** One line of the picker's list. */
sealed interface PickerItem {
    val key: String

    data class Person(val row: PickRow) : PickerItem {
        override val key: String get() = "p:" + row.person.username
    }

    data object Asking : PickerItem {
        override val key: String get() = "asking"
    }

    data class Partial(val canRetry: Boolean) : PickerItem {
        override val key: String get() = "partial"
    }

    data object Nothing : PickerItem {
        override val key: String get() = "nothing"
    }
}

object PickerLines {
    /**
     * The people of [results]: the found people and the direct messages the user has (a `@`
     * search lists those as rooms; a direct room's name is its partner's user name), each user
     * name once, in the facade's order, never the user's own ([me]: a direct message with
     * oneself is not offered). Each is named the same way: the display name where there is one
     * (a direct room's title), the user name beside it.
     */
    fun people(results: FindResults?, chosen: List<Chosen>, me: String? = null): List<PickRow> {
        if (results == null) return emptyList()
        val picked = chosen.mapTo(HashSet()) { it.username }
        val seen = HashSet<String>()
        me?.let { seen += it }
        val out = ArrayList<PickRow>()
        for (p in results.people) {
            val u = p.user.username
            if (u.isEmpty() || NewRules.isMe(u, me) || !seen.add(u)) continue
            val title = p.user.name?.takeIf { it.isNotBlank() } ?: u
            out += PickRow(Chosen(u, title), p.user.avatarUrl, p.user.status, u in picked)
        }
        for (r in results.rooms) {
            if (r.kind != RoomKind.Direct || r.name.isEmpty() || NewRules.isMe(r.name, me) || !seen.add(r.name)) continue
            out += PickRow(Chosen(r.name, r.title.ifBlank { r.name }), r.avatarUrl, null, r.name in picked)
        }
        return out
    }

    /** The picker's lines for the field's text [typed]: the rows of an answer for exactly this text, never an older one's. */
    fun of(find: FindState, typed: String, chosen: List<Chosen>, me: String? = null): List<PickerItem> {
        val q = NewRules.query(typed)
        if (q.isEmpty()) return emptyList()
        val mine = find.text == q
        val out = ArrayList<PickerItem>()
        if (mine) people(find.results, chosen, me).mapTo(out) { PickerItem.Person(it) }
        val asking = if (mine) find.asking else FindRules.askable(q)
        when {
            asking -> out += PickerItem.Asking
            mine && find.partial -> out += PickerItem.Partial(find.canRetry)
            out.isEmpty() -> out += PickerItem.Nothing
        }
        return out
    }
}

/**
 * The people picker of the new direct message and the new room's members: a search over people
 * ([FindSearch] with the `@` scope) and the people chosen, at most [max], each once.
 */
class PeoplePicker(
    scope: CoroutineScope,
    pauseMs: Long,
    find: suspend (String) -> FindResults,
    log: (String) -> Unit,
    val max: Int,
    initial: List<Chosen> = emptyList(),
    /** The signed-in user's user name: never offered. */
    val me: () -> String? = { null },
) {
    private val lock = Any()
    private val chosenFlow = MutableStateFlow(initial.distinctBy { it.username }.take(max))
    private val typedFlow = MutableStateFlow("")

    /** The search under the field. */
    val search = FindSearch(scope, pauseMs, find, log)

    val chosen: StateFlow<List<Chosen>> = chosenFlow.asStateFlow()

    /** The field's text (kept across a rotation). */
    val typed: StateFlow<String> = typedFlow.asStateFlow()

    /** The field holds [input], cut to [NewRules.MAX_PICKER_TEXT] (a longer text is never asked). */
    fun type(input: String) {
        val text = TextLimits.cut(input, NewRules.MAX_PICKER_TEXT)
        typedFlow.value = text
        search.typed(NewRules.query(text))
    }

    /** Adds [person]; false when it is chosen already or the picker is full. */
    fun choose(person: Chosen): Boolean = synchronized(lock) {
        val now = chosenFlow.value
        if (now.size >= max || now.any { it.username == person.username }) return false
        chosenFlow.value = now + person
        true
    }

    fun remove(username: String) = synchronized(lock) {
        chosenFlow.update { list -> list.filterNot { it.username == username } }
    }

    /** A tap on a row: chosen ones go, others come (while there is room). */
    fun toggle(person: Chosen) = synchronized(lock) {
        if (chosenFlow.value.any { it.username == person.username }) remove(person.username) else choose(person)
    }

    val full: Boolean get() = chosenFlow.value.size >= max

    fun retry() = search.retry()

    fun close() = search.close()
}

/** What the new room's name field has been told by `check_room_name`. */
sealed interface NameState {
    /** The field is blank: nothing asked. */
    data object Blank : NameState

    /** [text] (trimmed) is being checked (or waits for the pause). */
    data class Checking(val text: String) : NameState

    data class Checked(val text: String, val check: NameCheck) : NameState

    /** The check of [text] failed: [why], with Retry once [canRetry]. */
    data class Failed(val text: String, val why: LocalizedText, val canRetry: Boolean) : NameState
}

/** The "Encrypted" switch of a new private group: its value, and [locked] on (the server encrypts every new group). */
data class EncryptSwitch(val on: Boolean, val locked: Boolean)

/** The form's fields: what survives a rotation and a process death. */
data class FormFields(
    val name: String = "",
    val topic: String = "",
    val members: List<Chosen> = emptyList(),
    val readOnly: Boolean = false,
    val broadcast: Boolean = false,
    /** The person's setting of the "Encrypted" switch; null: untouched (the facade's default). */
    val encrypted: Boolean? = null,
)

/**
 * The new room's form: [busy] while `create_room` runs; [error] a refusal's or failure's
 * sentence; [unknownOutcome] after an error that may follow a room made (no Create until the
 * name changes and is checked again); [created] the new room's id once the facade answered.
 */
data class FormState(
    val name: String = "",
    val topic: String = "",
    val readOnly: Boolean = false,
    val broadcast: Boolean = false,
    val encrypted: Boolean? = null,
    /** The account's abilities as last published (the "Encrypted" switch's offer); null before the first. */
    val abilities: Abilities? = null,
    val nameState: NameState = NameState.Blank,
    val busy: Boolean = false,
    val error: LocalizedText? = null,
    val unknownOutcome: Boolean = false,
    val created: String? = null,
)

object FormRules {
    /** The longest name the facade takes, in characters. */
    const val MAX_NAME = 256

    /** The longest topic the facade takes, in characters (`create_room`: 1,000). */
    const val MAX_TOPIC = 1_000

    /** [f] within the limits: what the form holds and the activity's state keeps. */
    fun bounded(f: FormFields): FormFields = f.copy(name = TextLimits.cut(f.name, MAX_NAME), topic = TextLimits.cut(f.topic, MAX_TOPIC))

    /** Create takes a tap only for a name checked `Ok` as it stands, while nothing runs or waits for the user. */
    fun canCreate(s: FormState): Boolean {
        val n = s.nameState
        return !s.busy && s.created == null && !s.unknownOutcome &&
            n is NameState.Checked && n.check == NameCheck.OK && n.text == s.name.trim()
    }

    /** The line under the name field; null while nothing is known. */
    fun nameLine(n: NameState): LocalizedText? = when (n) {
        NameState.Blank, is NameState.Checking -> null
        is NameState.Failed -> n.why
        is NameState.Checked -> when (n.check) {
            NameCheck.OK -> text("create_room.name_free")
            NameCheck.EMPTY -> text("create_room.err_name_empty")
            NameCheck.INVALID -> text("create_room.err_name_invalid")
            NameCheck.TAKEN -> text("create_room.err_name_taken")
        }
    }

    /**
     * The "Encrypted" switch of a private group's form, from the facade's abilities only: none
     * for a channel, before the abilities are known or where `create_encrypted` does not offer
     * it; on and [EncryptSwitch.locked] where `create_encrypted_forced`; otherwise the person's
     * [choice], or `create_encrypted_default` while they have not touched it.
     */
    fun encryptSwitch(isPrivate: Boolean, a: Abilities?, choice: Boolean?): EncryptSwitch? = when {
        !isPrivate || a == null || !a.createEncrypted -> null
        a.createEncryptedForced -> EncryptSwitch(on = true, locked = true)
        else -> EncryptSwitch(on = choice ?: a.createEncryptedDefault, locked = false)
    }

    /** The switch's help line: the forced one says that every new private group is encrypted. */
    fun encryptHelp(sw: EncryptSwitch): LocalizedText =
        if (sw.locked) text("mobile.new.encrypted_forced") else text("mobile.new.encrypted_help")

    /** Whether [nameLine] is an error. */
    fun nameBad(n: NameState): Boolean = n is NameState.Failed || n is NameState.Checked && n.check != NameCheck.OK

    /**
     * Errors after which the room may exist all the same (the facade's guide): a creation the
     * server may have carried out, said so, and not offered again blindly.
     */
    fun unknownOutcome(kind: ErrorKind): Boolean =
        kind == ErrorKind.Network || kind == ErrorKind.Timeout || kind == ErrorKind.Server || kind is ErrorKind.RateLimited
}

/**
 * The form of a new channel ([isPrivate] false) or private group: the name checked with
 * [check] after a pause in typing (an answer for an older text is ignored), the topic, the
 * members ([members]), read-only and broadcast (broadcast turns read-only on and holds it, as
 * the desktop). [makeRoom] runs `create_room`; nothing is shown as created before it answered.
 */
class NewRoomForm(
    private val scope: CoroutineScope,
    private val pauseMs: Long,
    val isPrivate: Boolean,
    private val check: suspend (String) -> NameCheck,
    private val makeRoom: suspend (NewRoom) -> String,
    private val log: (String) -> Unit,
    fields: FormFields,
    val members: PeoplePicker,
    abilities: Flow<Abilities?> = flowOf(null),
) {
    private val lock = Any()
    private var seq = 0L
    private var checkJob: Job? = null
    private var waitJob: Job? = null
    private val stateFlow = MutableStateFlow(
        FormRules.bounded(fields).let { f -> FormState(f.name, f.topic, f.readOnly || f.broadcast, f.broadcast, f.encrypted) },
    )

    val state: StateFlow<FormState> = stateFlow.asStateFlow()

    init {
        // A restored name is checked again at once.
        synchronized(lock) { recheck(pause = false) }
        scope.launch { abilities.collect { a -> stateFlow.update { it.copy(abilities = a) } } }
    }

    /** The name field holds [input], kept within [FormRules.MAX_NAME] ([TextLimits.fit]). */
    fun name(input: String) = synchronized(lock) {
        val s = stateFlow.value
        val typed = TextLimits.fit(s.name, input, FormRules.MAX_NAME)
        if (typed == s.name) return
        val again = typed.trim() != s.name.trim()
        stateFlow.value = s.copy(name = typed)
        if (again) {
            stateFlow.update { it.copy(error = null, unknownOutcome = false) }
            recheck(pause = true)
        }
    }

    /** The topic field holds [input], kept within [FormRules.MAX_TOPIC] ([TextLimits.fit]). */
    fun topic(input: String) = stateFlow.update { it.copy(topic = TextLimits.fit(it.topic, input, FormRules.MAX_TOPIC)) }

    /** Read-only follows the switch, except while broadcast holds it on. */
    fun readOnly(on: Boolean) = stateFlow.update { if (it.broadcast) it else it.copy(readOnly = on) }

    /** Broadcast turns read-only on; switched off, it leaves read-only as it is (the desktop's dialog does the same). */
    fun broadcast(on: Boolean) = stateFlow.update { it.copy(broadcast = on, readOnly = if (on) true else it.readOnly) }

    /** The "Encrypted" switch, only while it is offered and not locked ([FormRules.encryptSwitch]). */
    fun encrypted(on: Boolean) = stateFlow.update {
        val sw = FormRules.encryptSwitch(isPrivate, it.abilities, it.encrypted)
        if (sw == null || sw.locked) it else it.copy(encrypted = on)
    }

    /** Asks the name check again now (its Retry). */
    fun retryCheck() = synchronized(lock) {
        val n = stateFlow.value.nameState
        if (n is NameState.Failed && n.canRetry) recheck(pause = false)
    }

    /** The fields for the activity's saved state. */
    fun fields(): FormFields {
        val s = stateFlow.value
        return FormFields(s.name, s.topic, members.chosen.value, s.readOnly, s.broadcast, s.encrypted)
    }

    fun create(): Unit = synchronized(lock) {
        val s = stateFlow.value
        if (!FormRules.canCreate(s)) return
        stateFlow.value = s.copy(busy = true, error = null)
        val room = NewRoom(
            isPrivate,
            s.name.trim(),
            s.topic.trim().takeIf { it.isNotEmpty() },
            members.chosen.value.map { it.username },
            s.readOnly,
            s.broadcast,
            // As the switch shows it: false where it is not offered (the facade refuses it there).
            encrypted = FormRules.encryptSwitch(isPrivate, s.abilities, s.encrypted)?.on == true,
        )
        scope.launch {
            val answer = try {
                Result.success(makeRoom(room))
            } catch (e: CancellationException) {
                throw e
            } catch (e: FfiException) {
                Result.failure(e)
            }
            synchronized(lock) { answered(room.name, answer) }
        }
        Unit
    }

    /** Under [lock]: the answer of `create_room` for name [name]. */
    private fun answered(name: String, answer: Result<String>) {
        answer.fold(
            // Busy until the screen gives way to the new room.
            onSuccess = { rid -> stateFlow.update { it.copy(created = rid) } },
            onFailure = { e ->
                val info = ErrorText.info(e as FfiException)
                log("create room failed: ${e.javaClass.simpleName}")
                val kind = info.kind
                val refusal = (kind as? ErrorKind.Refused)?.refusal
                stateFlow.update { s ->
                    // The name's line says it, as long as the field still holds that name.
                    val sameName = s.name.trim() == name
                    when {
                        refusal == Refusal.NAME_TAKEN && sameName ->
                            s.copy(busy = false, nameState = NameState.Checked(name, NameCheck.TAKEN))
                        refusal == Refusal.NAME_INVALID && sameName ->
                            s.copy(busy = false, nameState = NameState.Checked(name, NameCheck.INVALID))
                        refusal == Refusal.NOT_ALLOWED -> s.copy(busy = false, error = text("create_room.not_allowed"))
                        FormRules.unknownOutcome(kind) -> s.copy(busy = false, error = text("mobile.new.maybe_created"), unknownOutcome = true)
                        else -> s.copy(busy = false, error = ErrorText.room(info))
                    }
                }
            },
        )
    }

    /** Under [lock]: checks the name on screen (after the pause when [pause]); an older answer is dropped. */
    private fun recheck(pause: Boolean) {
        val mine = ++seq
        checkJob?.cancel()
        waitJob?.cancel()
        val name = stateFlow.value.name.trim()
        if (name.isEmpty()) {
            stateFlow.update { it.copy(nameState = NameState.Blank) }
            return
        }
        stateFlow.update { it.copy(nameState = NameState.Checking(name)) }
        checkJob = scope.launch {
            if (pause) delay(pauseMs)
            val answer = try {
                Result.success(check(name))
            } catch (e: CancellationException) {
                throw e
            } catch (e: FfiException) {
                Result.failure(e)
            }
            synchronized(lock) {
                if (mine != seq) return@launch
                answer.fold(
                    onSuccess = { c -> stateFlow.update { it.copy(nameState = NameState.Checked(name, c)) } },
                    onFailure = { e ->
                        val info = ErrorText.info(e as FfiException)
                        log("name check failed: ${e.javaClass.simpleName}")
                        val wait = (info.kind as? ErrorKind.RateLimited)?.retryAfterMs
                        stateFlow.update { it.copy(nameState = NameState.Failed(name, ErrorText.room(info), canRetry = wait == null)) }
                        if (wait != null) {
                            waitJob = scope.launch {
                                delay(wait.toSafeLong())
                                synchronized(lock) {
                                    if (mine == seq) {
                                        stateFlow.update { s ->
                                            val n = s.nameState
                                            if (n is NameState.Failed) s.copy(nameState = n.copy(canRetry = true)) else s
                                        }
                                    }
                                }
                            }
                        }
                    },
                )
            }
        }
    }

    fun close() = synchronized(lock) {
        seq++
        members.close()
        scope.cancel()
    }
}

/** What [AppCore.newScreen] holds: the screen of [key] with its model, kept across a rotation. */
sealed class NewScreen {
    abstract val key: OpenNew

    internal abstract fun close()

    /** "New direct message": the people picker, then Start ([AppCore.startDirect]). */
    class Direct internal constructor(override val key: OpenNew, val picker: PeoplePicker, private val scope: CoroutineScope) : NewScreen() {
        override fun close() {
            picker.close()
            scope.cancel()
        }
    }

    /** The form of a new channel or private group. */
    class Room internal constructor(override val key: OpenNew, val form: NewRoomForm) : NewScreen() {
        override fun close() = form.close()
    }
}
