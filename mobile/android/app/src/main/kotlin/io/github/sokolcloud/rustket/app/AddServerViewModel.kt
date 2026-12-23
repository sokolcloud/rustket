package io.github.sokolcloud.rustket.app

import android.app.Application
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import io.github.sokolcloud.rustket.RustketApp
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.ServerCandidate
import io.github.sokolcloud.rustket.ffi.ServerCandidateInfo
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

sealed interface AddServerPhase {
    /** The address field; [error] is why the last probe failed, or the add; [tries]: how many did, so that the same error again is another answer. */
    data class Edit(val error: LocalizedText? = null, val tries: Int = 0) : AddServerPhase

    data object Probing : AddServerPhase

    /** The probed server, shown before it is added. */
    data class Found(val info: ServerCandidateInfo, val adding: Boolean = false) : AddServerPhase
}

object AddServerRules {
    /** Whether leaving "add server" stops what it does: everything but an add under way. */
    fun leavingCancels(phase: AddServerPhase): Boolean = !(phase is AddServerPhase.Found && phase.adding)
}

/**
 * The "add server" screen: the address (kept in memory only: an address may carry a
 * password), the probe and the candidate it found, which is released when it is replaced or
 * the screen goes.
 */
class AddServerViewModel(application: Application) : AndroidViewModel(application) {
    private val core = (application as RustketApp).core
    private val addressFlow = MutableStateFlow("")
    private val phaseFlow = MutableStateFlow<AddServerPhase>(AddServerPhase.Edit())
    private var candidate: ServerCandidate? = null
    private var job: Job? = null
    private var tries = 0
    private var request: Long? = null

    val address: StateFlow<String> = addressFlow.asStateFlow()
    val phase: StateFlow<AddServerPhase> = phaseFlow.asStateFlow()

    init {
        // Every way out of "add server" (cancel, back, a workspace picked in the menu, a link,
        // the server added) clears it; a rotation keeps it.
        viewModelScope.launch {
            var shown = false
            core.nav.collect { nav ->
                val showing = nav.addServer != null
                if (shown && !showing) clear()
                shown = showing
            }
        }
    }

    /** Applies an "add server" request once (a link fills in its address). */
    fun apply(request: AddServerRequest) {
        if (this.request == request.id) return
        this.request = request.id
        reset()
        // A new request starts from its own address (a link's) or an empty field.
        addressFlow.value = request.prefill ?: ""
    }

    fun setAddress(value: String) {
        // The field stays on screen while the address is probed: what is typed then is not taken.
        if (phaseFlow.value !is AddServerPhase.Edit) return
        addressFlow.value = value
        phaseFlow.value = AddServerPhase.Edit()
    }

    fun probe() {
        val url = addressFlow.value.trim()
        if (url.isEmpty() || phaseFlow.value !is AddServerPhase.Edit) return
        phaseFlow.value = AddServerPhase.Probing
        // The state changes on the main thread, so that back() and a result never interleave.
        job = viewModelScope.launch {
            // Set inside the probe's context, so that a candidate whose result the cancellation
            // drops (back pressed as the probe returns) is still released.
            var probed: ServerCandidate? = null
            phaseFlow.value = try {
                val found = try {
                    withContext(Dispatchers.Default) { core.probe(url).also { probed = it } }
                } catch (e: CancellationException) {
                    probed?.close()
                    throw e
                }
                replaceCandidate(found)
                AddServerPhase.Found(withContext(Dispatchers.Default) { found.info() })
            } catch (e: FfiException) {
                AddServerPhase.Edit(ErrorText.of(e), ++tries)
            }
        }
    }

    fun add() {
        val found = phaseFlow.value as? AddServerPhase.Found ?: return
        val c = candidate ?: return
        if (found.adding) return
        phaseFlow.value = found.copy(adding = true)
        job = viewModelScope.launch {
            try {
                withContext(Dispatchers.Default) { core.addServer(c) }
                addressFlow.value = ""
                phaseFlow.value = AddServerPhase.Edit()
            } catch (e: FfiException) {
                phaseFlow.value = AddServerPhase.Edit(ErrorText.of(e), ++tries)
            } finally {
                job = null
                replaceCandidate(null)
            }
        }
    }

    /**
     * The screen is left (cancel, back, "open it"): the address and the candidate go now, not
     * at the next request.
     */
    fun clear() {
        // An add that has started is let finish (the server is being written to the config);
        // it empties the screen itself when it ends.
        if (!AddServerRules.leavingCancels(phaseFlow.value)) return
        reset()
        addressFlow.value = ""
    }

    /** Back from the probe or the candidate to the address; false when already there. */
    fun back(): Boolean {
        when (val phase = phaseFlow.value) {
            is AddServerPhase.Edit -> return false
            // The server is being written to the config: let it finish.
            is AddServerPhase.Found -> if (phase.adding) return true
            AddServerPhase.Probing -> Unit
        }
        reset()
        return true
    }

    private fun reset() {
        job?.cancel()
        job = null
        replaceCandidate(null)
        phaseFlow.value = AddServerPhase.Edit()
    }

    // Main thread only.
    private fun replaceCandidate(next: ServerCandidate?) {
        val old = candidate
        candidate = next
        if (old !== next) old?.close()
    }

    override fun onCleared() {
        job?.cancel()
        replaceCandidate(null)
    }
}
