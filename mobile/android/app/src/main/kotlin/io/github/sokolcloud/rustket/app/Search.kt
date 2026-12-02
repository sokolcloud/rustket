package io.github.sokolcloud.rustket.app

import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch

/** The room search of one account: closed (null query) or open with what is typed. */
data class SearchState(val query: String) {
    /** The filter this search asks the list for (the core trims it too). */
    val filter: String get() = query.trim()
}

/**
 * Sends an account's room filter (`Account.set_room_filter`) after a pause in typing
 * ([pauseMs]): each keystroke restarts the wait, so only what stands when the user stops is
 * sent. Closing the search sends the empty filter at once. [send] (a call into the core) runs on
 * [scope], never on the caller's thread, one filter at a time in the order they were decided.
 * [sent] is the last filter sent.
 */
class FilterSender(
    private val scope: CoroutineScope,
    private val pauseMs: Long,
    private val send: (String) -> Unit,
) {
    private val lock = Any()
    private var pending: Job? = null
    private val sentFlow = MutableStateFlow<String?>(null)
    private val queue = Channel<String>(Channel.UNLIMITED)

    val sent: StateFlow<String?> = sentFlow.asStateFlow()

    /** The sending loop; its owner cancels it with the account's other jobs. */
    val job: Job = scope.launch {
        for (filter in queue) {
            // One failed call (an account closed meanwhile) must not end the loop: every later
            // filter would wait in the queue for good.
            try {
                send(filter)
                sentFlow.value = filter
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                // The facade's error says nothing the search could show; the next one is sent.
            }
        }
    }

    /** The user typed; [filter] goes out once typing pauses. */
    fun typed(filter: String) = synchronized(lock) {
        pending?.cancel()
        pending = scope.launch {
            delay(pauseMs)
            synchronized(lock) {
                // A newer keystroke or a close replaced this one meanwhile.
                if (pending != coroutineContext[Job]) return@launch
                pending = null
                emit(filter)
            }
        }
    }

    /** Sends [filter] now (the search closed: ""), dropping a pending one. */
    fun now(filter: String) = synchronized(lock) {
        pending?.cancel()
        pending = null
        emit(filter)
    }

    /** Under [lock], so that a pause that ends as the search closes cannot send after it. */
    private fun emit(filter: String) {
        queue.trySend(filter)
    }
}
