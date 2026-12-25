package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.LocalizedText
import kotlin.time.Duration.Companion.hours
import kotlin.time.Duration.Companion.seconds
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull

// The age check of an installation from Google Play (mobile/android/README.md, Age check). What it
// answers reaches no log line, no saved state and no toString().

/** Why the app is closed: the person is under 18, or the store does not know their age yet. */
enum class AgeReason {
    ADULTS,
    CONFIRM,
    ;

    override fun toString(): String = "AgeReason"
}

/** What the store says to a request for the age range. */
enum class AgeAccess {
    SHARED,
    VERIFICATION_REQUIRED,

    /** Not shared, or an answer this version does not know. */
    OTHER,
    ;

    override fun toString(): String = "AgeAccess"
}

/** A call to the store failed: with [code], the name of its error constant, when it gave one. */
class AgeFailure(val code: String?, val retryable: Boolean) : Exception("age check failed")

/** The store and its calls ([io.github.sokolcloud.rustket.age.PlayAge]; tests answer them). Any exception is a failure. */
interface AgeCalls {
    /** Whether the store installed this app; otherwise nothing below is ever called. */
    fun fromStore(): Boolean

    /** Whether the law where the person is makes the store share their age. */
    suspend fun mandatory(): Boolean

    /** Asks for the age range. Outside those places the store would ask the person: only after [mandatory]. */
    suspend fun access(): AgeAccess

    /** The upper end of the shared age range; null: open-ended, or none was given. */
    suspend fun upper(): Int?

    companion object {
        /** Not from the store (tests, previews). */
        val NONE: AgeCalls = object : AgeCalls {
            override fun fromStore() = false

            override suspend fun mandatory() = false

            override suspend fun access() = AgeAccess.OTHER

            override suspend fun upper(): Int? = null
        }
    }
}

/**
 * What the screen shows: [closed] while the app is closed, [checking] while a check runs, and how
 * the last one ended when it did not open the app: it [failed], or it left the app closed as it was
 * ([unchanged]).
 */
class AgeState(
    val closed: AgeReason? = null,
    val checking: Boolean = false,
    val failed: Boolean = false,
    val unchanged: Boolean = false,
) {
    override fun toString(): String = "AgeState"
}

object AgeRules {
    /** Rustket is offered to people of this age and over. */
    const val ADULT = 18

    /** An older answer is asked again at the next return to the foreground. */
    val VALID_MS = 24.hours.inWholeMilliseconds

    /** How long one call is waited for. */
    val CALL_MS = 15.seconds.inWholeMilliseconds

    /** The pauses before the second and the third attempt of a check. */
    val PAUSES_MS = listOf(2.seconds.inWholeMilliseconds, 8.seconds.inWholeMilliseconds)

    /** What a shared age range with the upper end [upper] means; null: open. */
    fun ofRange(upper: Int?): AgeReason? = if (upper != null && upper < ADULT) AgeReason.ADULTS else null
}

/**
 * Asks the store for the person's age range where the law requires it, and says whether the app is
 * closed ([state]). It asks when the app comes to the foreground (the first time in the process,
 * while closed, after a failure, or when the answer is older than [AgeRules.VALID_MS]) and at
 * [again]; one check at a time. A failure changes nothing of the answer before it; a retryable one
 * is tried again after [AgeRules.PAUSES_MS], only while the app is in the foreground.
 *
 * The answer lives in this object only. A new process asks again: an answer kept on the device would
 * be a record of the person's age, and could outlive what it says.
 */
class AgeModel(
    private val calls: AgeCalls,
    private val scope: CoroutineScope,
    /** Monotonic milliseconds. */
    private val clock: () -> Long,
    /** The app closed (true) or opened again; [state] says so already. One call at a time. */
    private val changed: (Boolean) -> Unit,
    private val log: (String) -> Unit,
) {
    private val lock = Any()
    private val front = MutableStateFlow(false)
    private val flow = MutableStateFlow(AgeState())
    private val ended = CompletableDeferred<Unit>()
    private var running = false

    /** When the last answer came; null: none yet. */
    private var answeredAt: Long? = null

    val state: StateFlow<AgeState> = flow.asStateFlow()

    val closed: Boolean get() = flow.value.closed != null

    /** Whether this installation is checked at all. */
    val asks: Boolean by lazy { calls.fromStore() }

    override fun toString(): String = "AgeModel"

    fun foreground() {
        front.value = true
        check(due = true)
    }

    fun background() {
        front.value = false
    }

    /** "Check again". */
    fun again() = check(due = false)

    /** Waits for the end of the process's first check. */
    suspend fun firstCheck() = ended.await()

    private fun check(due: Boolean) {
        synchronized(lock) {
            if (running || due && !isDue()) return
            running = true
        }
        scope.launch {
            if (asks) {
                flow.value = AgeState(flow.value.closed, checking = true)
                end(answer())
            }
            // Another installation stays `running`: it never checks.
        }
    }

    /** A failure answers nothing: what was due before it still is. */
    private fun isDue(): Boolean {
        val at = answeredAt
        return at == null || closed || clock() - at >= AgeRules.VALID_MS
    }

    private class Answer(val closed: AgeReason?)

    private fun end(answer: Answer?) {
        val before = flow.value.closed
        val now = if (answer != null) answer.closed else before
        try {
            if ((now != null) != (before != null)) {
                flow.value = AgeState(now, checking = true)
                changed(now != null)
            }
        } finally {
            // Whatever [changed] throws, the app can be checked again.
            synchronized(lock) {
                if (answer != null) answeredAt = clock()
                running = false
                flow.value = AgeState(now, failed = answer == null, unchanged = answer != null && now != null && now == before)
            }
            ended.complete(Unit)
        }
    }

    /** The check with its attempts; null: it failed. */
    private suspend fun answer(): Answer? {
        var pauses = AgeRules.PAUSES_MS
        while (true) {
            val failure = try {
                return Answer(ask())
            } catch (e: Throwable) {
                // The end of the scope stops the check; a call that was cancelled only failed. An
                // error too: the library may lack what an old device or store has not.
                currentCoroutineContext().ensureActive()
                e as? AgeFailure
            }
            log(listOfNotNull("age check failed", failure?.code).joinToString(": "))
            if (failure?.retryable != true || pauses.isEmpty()) return null
            val left = withTimeoutOrNull(pauses.first()) { front.first { !it } } != null
            pauses = pauses.drop(1)
            if (left) {
                // No attempt while the app is away; the return begins anew.
                front.first { it }
                pauses = AgeRules.PAUSES_MS
            }
        }
    }

    private suspend fun ask(): AgeReason? {
        if (!bounded { calls.mandatory() }) return null
        return when (bounded { calls.access() }) {
            AgeAccess.SHARED -> AgeRules.ofRange(bounded { calls.upper() })
            AgeAccess.VERIFICATION_REQUIRED -> AgeReason.CONFIRM
            AgeAccess.OTHER -> null
        }
    }

    private suspend fun <T> bounded(call: suspend () -> T): T {
        // In a list: an answer may be null.
        val answer = withTimeoutOrNull(AgeRules.CALL_MS) { listOf(call()) } ?: throw AgeFailure(null, retryable = true)
        return answer.single()
    }
}

/** The words of the closed app's screen; [store]: the store's name, which no text holds itself. */
object AgeTexts {
    fun title(why: AgeReason): LocalizedText = when (why) {
        AgeReason.ADULTS -> text("mobile.age.adults_title")
        AgeReason.CONFIRM -> text("mobile.age.confirm_title")
    }

    /** What happened and what to do, a paragraph each. */
    fun body(why: AgeReason, store: String): List<LocalizedText> = when (why) {
        AgeReason.ADULTS -> listOf(text("mobile.age.adults_body", "store" to store), text("mobile.age.adults_wrong", "store" to store))
        AgeReason.CONFIRM -> listOf(text("mobile.age.confirm_body", "store" to store))
    }

    fun privacy(store: String): LocalizedText = text("mobile.age.privacy", "store" to store)

    fun open(store: String): LocalizedText = text("mobile.age.open_store", "store" to store)

    fun failed(store: String): LocalizedText = text("mobile.age.failed", "store" to store)
}

/** What started last (an activity), only until it stops: nothing of it is held after. */
class LastStarted<T : Any> {
    @Volatile private var now: T? = null

    fun started(it: T) {
        now = it
    }

    fun stopped(it: T) {
        if (now === it) now = null
    }

    fun get(): T? = now
}
