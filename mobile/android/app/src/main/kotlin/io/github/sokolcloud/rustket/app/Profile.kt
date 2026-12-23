package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.Account
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.FieldError
import io.github.sokolcloud.rustket.ffi.FieldState
import io.github.sokolcloud.rustket.ffi.FileToSend
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.OwnProfile
import io.github.sokolcloud.rustket.ffi.ProfileCheck
import io.github.sokolcloud.rustket.ffi.ProfileEdits
import io.github.sokolcloud.rustket.ffi.ProfileField
import io.github.sokolcloud.rustket.ffi.Refusal
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

/** The facade's own-profile calls of one account (docs/mobile.md, "Own profile"); tests answer them. */
interface ProfileCalls {
    suspend fun profile(): OwnProfile

    /** Synchronous and cheap: called on every change of the form. */
    fun check(edits: ProfileEdits): ProfileCheck

    suspend fun save(edits: ProfileEdits): OwnProfile

    suspend fun setAvatar(file: FileToSend)

    suspend fun resetAvatar()

    companion object {
        fun of(account: Account): ProfileCalls = object : ProfileCalls {
            override suspend fun profile(): OwnProfile = account.profile()

            override fun check(edits: ProfileEdits): ProfileCheck = account.checkProfile(edits)

            override suspend fun save(edits: ProfileEdits): OwnProfile = account.saveProfile(edits)

            override suspend fun setAvatar(file: FileToSend) = account.setAvatar(file)

            override suspend fun resetAvatar() = account.resetAvatar()
        }
    }
}

/** A field of the form. */
enum class ProfileInput { NAME, NICKNAME, BIO }

/** A write of the profile screen: what the user tapped (PASSWORD, EMAIL and KEYS: the credentials' sheet, [CredentialModel]; DELETE: [DeleteModel]). */
enum class ProfileWrite { SAVE, AVATAR, RESET, PASSWORD, EMAIL, KEYS, DELETE }

/** What the user typed into each field; null: untouched (the field shows the stored value). Never written out. */
data class ProfileForm(val name: String? = null, val nickname: String? = null, val bio: String? = null) {
    fun of(input: ProfileInput): String? = when (input) {
        ProfileInput.NAME -> name
        ProfileInput.NICKNAME -> nickname
        ProfileInput.BIO -> bio
    }

    fun with(input: ProfileInput, text: String): ProfileForm = when (input) {
        ProfileInput.NAME -> copy(name = text)
        ProfileInput.NICKNAME -> copy(nickname = text)
        ProfileInput.BIO -> copy(bio = text)
    }

    val touched: Boolean get() = name != null || nickname != null || bio != null

    override fun toString(): String = "ProfileForm(name=${name?.length}, nickname=${nickname?.length}, bio=${bio?.length})"
}

/** A sentence about how [write] ended: [error] in the error colour; [unsure]: the answer is not known. */
data class ProfileSaid(val write: ProfileWrite, val text: LocalizedText, val error: Boolean, val unsure: Boolean = false)

object ProfileRules {
    /** The name has no limit of its own: an input takes at most what the facade keeps of it (a label of 300). */
    const val NAME_MAX = 300

    fun field(profile: OwnProfile, input: ProfileInput): ProfileField = when (input) {
        ProfileInput.NAME -> profile.name
        ProfileInput.NICKNAME -> profile.nickname
        ProfileInput.BIO -> profile.bio
    }

    /** The value a field shows: what the user typed, else the stored value. */
    fun shown(form: ProfileForm, profile: OwnProfile, input: ProfileInput): String = form.of(input) ?: field(profile, input).value

    /** The edits a check or a save gets: only the fields the user touched and changed; an untouched one is null. */
    fun edits(form: ProfileForm, profile: OwnProfile): ProfileEdits = ProfileEdits(
        name = form.name?.takeIf { it != profile.name.value },
        nickname = form.nickname?.takeIf { it != profile.nickname.value },
        bio = form.bio?.takeIf { it != profile.bio.value },
    )

    /** Save takes a tap exactly when the check has no error, would send something, and nothing is being sent. */
    fun canSave(check: ProfileCheck?, sending: Boolean): Boolean =
        !sending && check != null && check.name == null && check.nickname == null && check.bio == null && check.changes

    /** The check's error of a field, under it. */
    fun errorKey(error: FieldError): LocalizedText = when (error) {
        FieldError.Required -> text("account.err_required")
        FieldError.NameChars -> text("account.err_name_chars")
        is FieldError.TooLong -> text("account.err_too_long", "max" to error.max.toLong())
        FieldError.Locked -> text("account.locked")
    }

    fun error(check: ProfileCheck?, input: ProfileInput): FieldError? = when (input) {
        ProfileInput.NAME -> check?.name
        ProfileInput.NICKNAME -> check?.nickname
        ProfileInput.BIO -> check?.bio
    }

    /** The server takes one save a minute: "try again in N s" from the facade's wait (rounded up), "shortly" without one. */
    fun rateLimitText(retryAfterMs: ULong?): LocalizedText {
        val ms = retryAfterMs?.toSafeLong()?.takeIf { it > 0 } ?: return text("account.err_rate_limited_soon")
        return text("account.err_rate_limited", "s" to Countdown.seconds(ms))
    }

    /** Whether leaving asks first: a field the user touched holds something other than the stored value. */
    fun discardAsks(form: ProfileForm, profile: OwnProfile?): Boolean {
        if (profile == null) return form.touched
        return ProfileInput.entries.any { i -> form.of(i)?.let { it != field(profile, i).value } == true }
    }

    /** The most UTF-16 code units (Kotlin's `String.length`) a field's input takes. */
    fun max(field: ProfileField): Int = field.maxChars?.toInt() ?: NAME_MAX

    /** Whether a field shows a counter: only where the facade names a limit. */
    fun counted(field: ProfileField): Boolean = field.maxChars != null

    /**
     * [new] as an edit of [old] within [max] UTF-16 code units: what the edit put in is cut so the
     * whole fits (never inside a surrogate pair); an edit that does not lengthen the text always
     * passes (a stored value already over the input's limit can still be shortened).
     */
    fun fit(old: String, new: String, max: Int): String {
        if (new.length <= max || new.length <= old.length) return new
        if (old.length > max) return old
        return StatusRules.fitText(old, new, max)
    }

    /** Whether the screen says "Not connected to the server.": the facade cannot send, or the account is not connected. */
    fun notConnected(s: ProfileState): Boolean = s.profile?.canSend == false || s.profile != null && !s.connected

    /** Whether the fields are all locked on the server (one line says so). */
    fun allLocked(profile: OwnProfile): Boolean = ProfileInput.entries.all { field(profile, it).state == FieldState.LOCKED }

    /** The sentence of a write that answered `Ok`. */
    fun done(write: ProfileWrite): ProfileSaid = ProfileSaid(
        write,
        when (write) {
            ProfileWrite.SAVE -> text("account.saved")
            ProfileWrite.AVATAR -> text("account.avatar_updated")
            ProfileWrite.RESET -> text("account.avatar_reset_done")
            ProfileWrite.PASSWORD -> text("mobile.profile.password_changed")
            ProfileWrite.EMAIL -> text("account.verification_sent")
            ProfileWrite.KEYS -> text("e2e.account_reset_done")
            ProfileWrite.DELETE -> text("legal.delete_done")
        },
        error = false,
    )

    /**
     * The sentence of how [write] ended with [e]. Only a refusal, a rate limit, `NotConnected`,
     * `NotSignedIn`, the account's end, the cleartext rule, `Unsupported` and `InvalidArgument`
     * mean nothing was done; `Network`, `Timeout`, `Server`, `Internal` and anything else mean the
     * answer is not known ([ProfileSaid.unsure]): the app never sends it again by itself.
     */
    fun errorText(write: ProfileWrite, e: Throwable): ProfileSaid {
        val avatar = write == ProfileWrite.AVATAR || write == ProfileWrite.RESET
        val kind = (e as? FfiException)?.let { ErrorText.info(it).kind }
        fun refused(t: LocalizedText) = ProfileSaid(write, t, error = true)
        return when {
            kind is ErrorKind.Refused -> refused(
                when (kind.refusal) {
                    Refusal.NOT_ALLOWED -> if (avatar) text("account.avatar_locked") else text("admin.not_allowed")
                    Refusal.FILE_TOO_LARGE -> text("account.avatar_too_large")
                    Refusal.FILE_TYPE_NOT_ALLOWED -> text("mobile.profile.avatar_type")
                    else -> ErrorText.refusal(kind.refusal, null)
                },
            )
            kind is ErrorKind.RateLimited -> refused(if (avatar) ErrorText.rateLimited(kind.retryAfterMs) else rateLimitText(kind.retryAfterMs))
            kind == ErrorKind.NotConnected -> refused(text("mobile.admin.not_connected"))
            kind == ErrorKind.NotSignedIn -> refused(text("mobile.error.not_signed_in"))
            kind == ErrorKind.AccountStopped -> refused(text("mobile.error.account_stopped"))
            kind == ErrorKind.CleartextNotAllowed -> refused(text("mobile.add_server.https_only"))
            kind == ErrorKind.Unsupported -> refused(text("mobile.status.unsupported"))
            kind == ErrorKind.InvalidArgument -> refused(if (avatar) text("mobile.send_files.read_failed") else text("mobile.profile.invalid"))
            else -> ProfileSaid(
                write,
                if (avatar) text("mobile.profile.avatar_maybe") else text("mobile.profile.maybe_saved"),
                error = true,
                unsure = true,
            )
        }
    }

    /** [said] as a notice once the screen is closed: a refusal says what did not change. */
    fun notice(said: ProfileSaid): LocalizedText = when {
        said.unsure -> said.text
        said.write == ProfileWrite.AVATAR || said.write == ProfileWrite.RESET -> text("mobile.profile.avatar_failed_why", "why" to said.text)
        else -> text("mobile.profile.failed_why", "why" to said.text)
    }

    /** The sentence of a profile that could not be read: signed out, the own record not there yet, or another failure. */
    fun readFailure(e: FfiException): LocalizedText = when (ErrorText.info(e).kind) {
        ErrorKind.NotSignedIn -> text("mobile.error.not_signed_in")
        ErrorKind.NotConnected -> text("mobile.invite.not_connected")
        else -> ErrorText.room(e)
    }

    /**
     * Why a picked picture cannot be taken now ([takes]: the model takes a tap), null when it can:
     * changing the avatar off, sending off (not connected), or the profile not read yet, another
     * write under way or a question on screen (choose it again).
     */
    fun pickRefused(s: ProfileState, takes: Boolean): LocalizedText? {
        val p = s.profile
        return when {
            p != null && !p.avatar.change -> text("account.avatar_locked")
            p != null && (!p.canSend || !s.connected) -> text("mobile.invite.not_connected")
            p == null || !takes -> text("mobile.profile.pick_again")
            else -> null
        }
    }

    /** The file `set_avatar` gets: the staged copy, as picked. */
    fun file(copy: StagedCopy): FileToSend = FileToSend(copy.file.absolutePath, copy.name, copy.mime)

    /** Whether the profile screen of [serverId] is open in [nav] (its model lives while it is). */
    fun onScreen(nav: NavState, serverId: String): Boolean = nav.accountScreen == serverId && nav.profile == serverId
}

/**
 * The profile screen of one account: open or closed, the [OwnProfile] read when it opens and
 * whenever the account's state changes while it is open ([stateChanged]), what the user typed
 * ([ProfileState.form]), the facade's check of it (run on every change, never on a timer), the
 * write under way and how the last one ended. Nothing is shown as saved before the facade says so.
 *
 * A write is the user's own tap, sent once: one at a time across save, set avatar and reset
 * avatar ([ProfileState.busy]), only while the profile says `can_send`, in [actionScope] (the
 * app's), so leaving the screen does not stop it. Its end: `Ok` shows the answer (a save's
 * profile, the facade's new picture); a refusal says why; an answer not known keeps what the user
 * typed with the "may have been saved" line. Once the screen is closed a failure is said by
 * [post]. Never repeated by the app.
 *
 * A picked picture is copied by [stage] (never past `avatar.max_bytes`: a larger one is refused
 * before any call and its partial copy deleted), sent, and its copy removed by [dropCopy] once
 * the call answered, whatever the answer.
 *
 * Lives in memory only (per account, for the life of the process): a rotation keeps the edits, a
 * process death does not.
 */
class ProfileModel(
    private val calls: ProfileCalls,
    private val scope: CoroutineScope,
    private val actionScope: CoroutineScope,
    /** Copies a picked item within the limit (on an I/O thread); throws [TooLargeException], [UnreadableException], an I/O error. */
    private val stage: suspend (PickedItem, Long) -> StagedCopy,
    private val dropCopy: (StagedCopy) -> Unit,
    private val post: (LocalizedText) -> Unit,
    private val log: (String) -> Unit,
) {
    private val lock = Any()
    private var reads = 0L
    private var readJob: Job? = null
    /** The reads up to this one began before the last unknown outcome: only a later one that succeeds clears its line. */
    private var unsureAt = 0L
    private val stateFlow = MutableStateFlow(ProfileState())

    val state: StateFlow<ProfileState> = stateFlow.asStateFlow()

    /** Opens the screen's model and reads the profile; a write under way stays shown. */
    fun open(): Unit = synchronized(lock) {
        val s = stateFlow.value
        if (s.open) return
        stateFlow.value = ProfileState(open = true, profile = s.profile, busy = s.busy, connected = s.connected)
        read()
    }

    /** The screen closed: the edits go; a write under way goes on (its failure is then said by [post]). */
    fun close(): Unit = synchronized(lock) {
        val s = stateFlow.value
        if (!s.open) return
        reads++
        readJob?.cancel()
        stateFlow.value = ProfileState(profile = s.profile, busy = s.busy, connected = s.connected)
    }

    /**
     * The navigation's collector: closes the model unless [shown] (read under the lock, against the
     * navigation as it is now). The screen opens the model when drawn ([open], under the same
     * lock), so a late pass for an older state cannot close the model the screen opened since.
     */
    fun closeUnless(shown: () -> Boolean): Unit = synchronized(lock) {
        if (!shown()) close()
    }

    /** The account's state changed: an open screen reads the profile again. */
    fun stateChanged(): Unit = synchronized(lock) {
        if (stateFlow.value.open) read()
    }

    /** "Retry" after the profile could not be read: reads it again. */
    fun retryRead(): Unit = synchronized(lock) {
        val s = stateFlow.value
        if (s.open && s.readFailure != null && !s.loading) read()
    }

    /** Whether a write takes a tap now: [editable], and the account connected. */
    fun takesATap(s: ProfileState = stateFlow.value): Boolean = editable(s) && s.connected

    /** Whether an edit takes a tap now: open, the profile allows sending, none runs, no question on screen (typing needs no connection). */
    fun editable(s: ProfileState = stateFlow.value): Boolean = s.open && s.busy == null && !s.asking && s.profile?.canSend == true

    /** The account's connection ([StatusText.online]): writes wait for it; what was typed stays. */
    fun connected(connected: Boolean): Unit = synchronized(lock) {
        stateFlow.update { it.copy(connected = connected) }
    }

    /** The user changed [input] to [text] (kept within its limit by the screen); the facade checks the form again. */
    fun type(input: ProfileInput, text: String): Unit = synchronized(lock) {
        val s = stateFlow.value
        val p = s.profile ?: return
        if (!editable(s) || ProfileRules.field(p, input).state != FieldState.EDITABLE) return
        val form = s.form.with(input, text)
        stateFlow.value = s.copy(form = form, check = check(form, p), said = s.said?.takeIf { it.write != ProfileWrite.SAVE })
    }

    /** Save: one `save_profile` with the touched fields, only when [ProfileRules.canSave]. */
    fun save() {
        val edits: ProfileEdits
        synchronized(lock) {
            val s = stateFlow.value
            val p = s.profile ?: return
            if (!takesATap(s) || !ProfileRules.canSave(s.check, sending = false)) return
            edits = ProfileRules.edits(s.form, p)
            stateFlow.value = s.copy(busy = ProfileWrite.SAVE, said = null)
        }
        actionScope.launch {
            val answer = try {
                Result.success(calls.save(edits))
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                Result.failure(e)
            }
            finish(ProfileWrite.SAVE, answer.exceptionOrNull(), answer.getOrNull())
        }
    }

    /**
     * A change of the credentials' sheet, or the account's deletion, takes the one write slot of this screen: true when it may
     * be sent now ([takesATap]); the slot is [write]'s until [endCredential].
     */
    internal fun beginCredential(write: ProfileWrite): Boolean = synchronized(lock) {
        val s = stateFlow.value
        if (!takesATap(s)) return false
        stateFlow.value = s.copy(busy = write)
        true
    }

    /** [write] answered; [saved]: the profile it returned (the newest: a read asked before it is dropped). The form stays. */
    internal fun endCredential(write: ProfileWrite, saved: OwnProfile?): Unit = synchronized(lock) {
        val s = stateFlow.value
        if (s.busy != write) return
        if (saved == null) {
            stateFlow.value = s.copy(busy = null)
            return
        }
        reads++
        readJob?.cancel()
        stateFlow.value = if (s.open) {
            s.copy(busy = null, profile = saved, loading = false, readFailure = null, check = check(s.form, saved))
        } else {
            s.copy(busy = null, profile = saved)
        }
    }

    /** Discard: the fields show the stored values again. */
    fun discard(): Unit = synchronized(lock) {
        val s = stateFlow.value
        if (!s.open || s.busy == ProfileWrite.SAVE) return
        stateFlow.value = s.copy(form = ProfileForm(), check = s.profile?.let { check(ProfileForm(), it) }, said = s.said?.takeIf { it.write != ProfileWrite.SAVE })
    }

    /** Back with changes: asks first (true: the screen stays); not while the save of those changes runs. */
    fun holdLeave(): Boolean = synchronized(lock) {
        val s = stateFlow.value
        if (!s.open || s.busy == ProfileWrite.SAVE || !ProfileRules.discardAsks(s.form, s.profile)) return false
        stateFlow.value = s.copy(asking = true)
        true
    }

    /** The answer to "Discard them?": true when the screen may close (the edits are gone). */
    fun answerDiscard(discard: Boolean): Boolean = synchronized(lock) {
        val s = stateFlow.value
        if (!s.asking) return false
        stateFlow.value = if (discard) s.copy(asking = false, form = ProfileForm()) else s.copy(asking = false)
        discard
    }

    /** "Choose a picture": [item] is copied within `avatar.max_bytes` and sent with `set_avatar`. */
    fun pickAvatar(item: PickedItem) {
        var max = 0L
        val refused: LocalizedText? = synchronized(lock) {
            val s = stateFlow.value
            val p = s.profile
            // A pick that cannot be sent now (it can come back after a process death, before the
            // profile is read, or after sending stopped while the picker was open): said, nothing
            // copied, nothing sent.
            val why = ProfileRules.pickRefused(s, takesATap(s))
            if (why != null || p == null) {
                if (s.open && why != null) stateFlow.value = s.copy(said = ProfileSaid(ProfileWrite.AVATAR, why, error = true))
                return@synchronized why
            }
            max = if (p.avatar.maxBytes > Long.MAX_VALUE.toULong()) Long.MAX_VALUE else p.avatar.maxBytes.toLong()
            stateFlow.value = s.copy(busy = ProfileWrite.AVATAR, said = null)
            null
        }
        if (refused != null) {
            log("avatar pick not taken")
            if (!stateFlow.value.open) post(text("mobile.profile.avatar_failed_why", "why" to refused))
            return
        }
        actionScope.launch {
            val copy = try {
                stage(item, max)
            } catch (e: CancellationException) {
                throw e
            } catch (e: TooLargeException) {
                // Refused before any call; the partial copy is already gone.
                finish(ProfileWrite.AVATAR, null, null, said = ProfileSaid(ProfileWrite.AVATAR, text("account.avatar_too_large"), error = true))
                return@launch
            } catch (e: Exception) {
                log("avatar copy failed: ${e.javaClass.simpleName}")
                finish(ProfileWrite.AVATAR, null, null, said = ProfileSaid(ProfileWrite.AVATAR, text("mobile.send_files.read_failed"), error = true))
                return@launch
            }
            val error = try {
                calls.setAvatar(ProfileRules.file(copy))
                null
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                e
            } finally {
                dropCopy(copy)
            }
            finish(ProfileWrite.AVATAR, error, null)
        }
    }

    /** "Use default": `reset_avatar`, asking nothing. */
    fun resetAvatar() {
        synchronized(lock) {
            val s = stateFlow.value
            val p = s.profile ?: return
            if (!takesATap(s) || !p.avatar.change) return
            stateFlow.value = s.copy(busy = ProfileWrite.RESET, said = null)
        }
        actionScope.launch {
            val error = try {
                calls.resetAvatar()
                null
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                e
            }
            finish(ProfileWrite.RESET, error, null)
        }
    }

    /** [write] ended: [error] (null: `Ok`), a save's new [saved] profile; [said] when it ended before any call. */
    private fun finish(write: ProfileWrite, error: Throwable?, saved: OwnProfile?, said: ProfileSaid? = null) {
        // Only the kinds: never a value, a path or a name.
        if (error != null) log("own profile ${write.name} failed: ${error.javaClass.simpleName}")
        val line = said ?: error?.let { ProfileRules.errorText(write, it) } ?: ProfileRules.done(write)
        val shown = synchronized(lock) {
            val s = stateFlow.value
            if (saved != null) {
                // The answer is the newest profile: a read asked before it must not put the old one back.
                reads++
                readJob?.cancel()
            }
            if (!s.open) {
                stateFlow.value = s.copy(busy = null, profile = saved ?: s.profile)
                return@synchronized false
            }
            stateFlow.value = if (saved != null) {
                // Saved: the fields show what the server holds now.
                s.copy(busy = null, profile = saved, loading = false, form = ProfileForm(), check = check(ProfileForm(), saved), said = line)
            } else {
                // Not known, or refused, or an avatar's answer: what the user typed stays.
                if (line.unsure) unsureAt = reads
                s.copy(busy = null, said = line)
            }
            true
        }
        if (!shown && line.error) post(ProfileRules.notice(line))
    }

    /** Under [lock]: the facade's check of [form]; null when it cannot check now (signed out, no record). */
    private fun check(form: ProfileForm, profile: OwnProfile): ProfileCheck? = try {
        calls.check(ProfileRules.edits(form, profile))
    } catch (e: FfiException) {
        log("profile check failed: ${e.javaClass.simpleName}")
        null
    }

    /** Under [lock]. */
    private fun read() {
        val mine = ++reads
        readJob?.cancel()
        stateFlow.update { it.copy(loading = it.profile == null, readFailure = null) }
        readJob = scope.launch {
            val answer = try {
                Result.success(calls.profile())
            } catch (e: CancellationException) {
                throw e
            } catch (e: FfiException) {
                Result.failure(e)
            }
            synchronized(lock) {
                if (mine != reads) return@launch
                answer.fold(
                    onSuccess = { p ->
                        // Untouched fields follow the stored values; touched ones keep the user's text, checked again.
                        // A read begun after an unknown outcome shows what the server has: its line goes.
                        val known = mine > unsureAt
                        stateFlow.update {
                            it.copy(
                                profile = p,
                                loading = false,
                                readFailure = null,
                                check = check(it.form, p),
                                said = it.said?.takeUnless { said -> said.unsure && known },
                            )
                        }
                    },
                    onFailure = { e ->
                        log("own profile read failed: ${e.javaClass.simpleName}")
                        // Signed out, or the own record not there yet: nothing to edit.
                        stateFlow.update { it.copy(profile = null, check = null, loading = false, readFailure = ProfileRules.readFailure(e as FfiException)) }
                    },
                )
            }
        }
    }

    override fun toString(): String = "ProfileModel(${stateFlow.value})"
}

/**
 * The profile screen's state: [open]; the [profile] last read ([loading] until the first answer;
 * [readFailure] when it could not be read: nothing to edit then); [form] what the user typed;
 * [check] the facade's check of it; [busy] the write under way; [said] how the last one ended;
 * [asking] "Discard them?" on screen; [connected] whether the account is connected
 * ([StatusText.online]: no write is sent while it is not).
 */
data class ProfileState(
    val open: Boolean = false,
    val profile: OwnProfile? = null,
    val loading: Boolean = false,
    val readFailure: LocalizedText? = null,
    val form: ProfileForm = ProfileForm(),
    val check: ProfileCheck? = null,
    val busy: ProfileWrite? = null,
    val said: ProfileSaid? = null,
    val asking: Boolean = false,
    val connected: Boolean = true,
) {
    // The profile's values and the user's texts are never written out.
    override fun toString(): String =
        "ProfileState(open=$open, profile=${profile != null}, loading=$loading, readFailure=${readFailure != null}, form=$form, " +
            "check=${check != null}, busy=$busy, said=${said?.write}, asking=$asking, connected=$connected)"
}
