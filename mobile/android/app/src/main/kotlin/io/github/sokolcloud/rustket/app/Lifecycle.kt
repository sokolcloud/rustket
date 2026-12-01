package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.LocalizedText
import java.util.concurrent.atomic.AtomicInteger
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch

/**
 * Tells when the app goes to the background and comes back, from the started activities
 * (`ActivityLifecycleCallbacks`, on the main thread). An activity stopped for a configuration
 * change (rotation) is not a move to the background: its successor starts at once. The first
 * start of the process is not a return either; [onForeground] follows only an [onBackground].
 */
class ForegroundTracker(
    private val onBackground: () -> Unit,
    private val onForeground: () -> Unit,
) {
    private var started = 0
    private var inBackground = false

    fun activityStarted() {
        started++
        if (started == 1 && inBackground) {
            inBackground = false
            onForeground()
        }
    }

    fun activityStopped(changingConfigurations: Boolean) {
        if (started > 0) started--
        if (started == 0 && !changingConfigurations && !inBackground) {
            inBackground = true
            onBackground()
        }
    }
}

/** The calls of the guide's lifecycle table, behind an interface so tests can record them. */
interface CoreLifecycle {
    suspend fun start()

    suspend fun suspendAll()

    fun resumeAll()

    suspend fun secretsStatus()
}

sealed interface StartState {
    data object Starting : StartState

    data object Started : StartState

    /** `start()` threw; [error] is its sentence. [LifecycleDriver.retryStart] tries again. */
    data class Failed(val error: LocalizedText) : StartState
}

/**
 * Runs `start()` once, then the moves to the background and back strictly in order, one at a
 * time, on [scope] (never the main thread): `suspend()` on the way out; `resume()` and
 * `secretsStatus()` on the way back. A move reported before `start()` finished waits for it.
 */
class LifecycleDriver(
    private val core: CoreLifecycle,
    private val scope: CoroutineScope,
    private val describe: (Throwable) -> LocalizedText,
    private val log: (String) -> Unit = {},
) {
    private enum class Move { BACKGROUND, FOREGROUND }

    private val moves = Channel<Move>(Channel.UNLIMITED)
    private val retries = Channel<Unit>(Channel.CONFLATED)
    private val stateFlow = MutableStateFlow<StartState>(StartState.Starting)
    private var job: Job? = null

    val state: StateFlow<StartState> = stateFlow.asStateFlow()

    fun launch() {
        if (job != null) return
        job = scope.launch {
            while (true) {
                stateFlow.value = StartState.Starting
                // Any exception: a panic in the core arrives as UniFFI's InternalException,
                // which is no FfiException, and must not end the loop.
                val failure = try {
                    core.start()
                    null
                } catch (e: CancellationException) {
                    throw e
                } catch (e: Exception) {
                    e
                }
                if (failure == null) break
                log("start failed: ${failure.javaClass.simpleName}")
                stateFlow.value = StartState.Failed(describe(failure))
                retries.receive()
            }
            stateFlow.value = StartState.Started
            secrets()
            for (move in moves) {
                when (move) {
                    Move.BACKGROUND -> guarded("suspend") { core.suspendAll() }
                    Move.FOREGROUND -> {
                        guarded("resume") { core.resumeAll() }
                        secrets()
                    }
                }
            }
        }
    }

    private suspend fun secrets() = guarded("secretsStatus") { core.secretsStatus() }

    private suspend fun guarded(what: String, call: suspend () -> Unit) {
        try {
            call()
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            log("$what failed: ${e.javaClass.simpleName}")
        }
    }

    fun retryStart() {
        retries.trySend(Unit)
    }

    /** Moves to the background reported so far (for the instrumented tests). */
    internal val backgroundMoves = AtomicInteger()

    fun background() {
        backgroundMoves.incrementAndGet()
        moves.trySend(Move.BACKGROUND)
    }

    fun foreground() {
        moves.trySend(Move.FOREGROUND)
    }
}

/**
 * Turns the default-network callbacks into `network_changed` reports. [initial] is the default
 * network when the callback was registered (null: there was none); the system then announces
 * that network once, which is not a change. Any other network becoming the default (a
 * handover, the first network after an offline start) or the network coming back after a loss
 * is reported online, the loss offline. Callbacks arrive on the system's connectivity thread;
 * the methods are synchronized.
 */
class NetworkReporter(initial: Long?, private val report: (Boolean) -> Unit) {
    private var current: Long? = initial

    @Synchronized
    fun available(network: Long) {
        val changed = current != network
        current = network
        if (changed) report(true)
    }

    @Synchronized
    fun lost(network: Long) {
        if (current != network) return
        current = null
        report(false)
    }
}
