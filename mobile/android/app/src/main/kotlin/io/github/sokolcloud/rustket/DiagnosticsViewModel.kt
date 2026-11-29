package io.github.sokolcloud.rustket

import android.app.Application
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import io.github.sokolcloud.rustket.ffi.ConnectionListener
import io.github.sokolcloud.rustket.ffi.ConnectionState
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.ffiVersion
import io.github.sokolcloud.rustket.ffi.hello
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

data class DiagnosticsState(
    val hello: String,
    val ffiVersion: String,
    /** Null while the first secretsStatus() call runs. */
    val secretsBackend: String? = null,
    val connectionStates: List<ConnectionState> = emptyList(),
    val pingResult: String? = null,
    val pinging: Boolean = false,
)

/** State of the diagnostics screen; every async facade call runs off the main thread. */
class DiagnosticsViewModel(application: Application) : AndroidViewModel(application) {
    private val rustket = (application as RustketApp).rustket

    private val _state = MutableStateFlow(
        DiagnosticsState(hello = hello("Android"), ffiVersion = ffiVersion()),
    )
    val state: StateFlow<DiagnosticsState> = _state.asStateFlow()

    // Called on a Rust runtime thread.
    private val listener = object : ConnectionListener {
        override fun onConnectionState(state: ConnectionState) {
            _state.update { it.copy(connectionStates = it.connectionStates + state) }
        }
    }

    init {
        viewModelScope.launch {
            val backend = withContext(Dispatchers.IO) {
                try {
                    rustket.secretsStatus().backend.name
                } catch (e: FfiException) {
                    describe(e)
                }
            }
            _state.update { it.copy(secretsBackend = backend) }
        }
    }

    fun ping() {
        if (_state.value.pinging) return
        _state.update { it.copy(pinging = true, connectionStates = emptyList(), pingResult = null) }
        viewModelScope.launch {
            val result = withContext(Dispatchers.IO) {
                rustket.setConnectionListener(listener)
                try {
                    rustket.ping(PING_DELAY_MS)
                } catch (e: FfiException) {
                    describe(e)
                }
            }
            _state.update { it.copy(pinging = false, pingResult = result) }
        }
    }

    override fun onCleared() {
        // The core outlives this ViewModel: do not leave it holding the listener.
        rustket.setConnectionListener(null)
    }

    private companion object {
        const val PING_DELAY_MS = 500UL

        fun describe(e: FfiException) = "${e.javaClass.simpleName}: ${e.message}"
    }
}
