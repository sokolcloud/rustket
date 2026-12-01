package io.github.sokolcloud.rustket

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Button
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.tooling.preview.Preview
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import io.github.sokolcloud.rustket.ffi.ConnectionState
import io.github.sokolcloud.rustket.ui.RustketTheme

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge()
        super.onCreate(savedInstanceState)
        setContent {
            RustketTheme {
                val model: DiagnosticsViewModel = viewModel()
                val state by model.state.collectAsStateWithLifecycle()
                DiagnosticsScreen(
                    versionName = BuildConfig.VERSION_NAME,
                    state = state,
                    onPing = model::ping,
                )
            }
        }
    }
}

@Composable
fun DiagnosticsScreen(
    versionName: String,
    state: DiagnosticsState,
    onPing: () -> Unit,
    modifier: Modifier = Modifier,
) {
    Scaffold(modifier = modifier.fillMaxSize()) { innerPadding ->
        Column(
            modifier = Modifier.fillMaxSize().padding(innerPadding).padding(24.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterVertically),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            Text(
                text = stringResource(R.string.app_name),
                style = MaterialTheme.typography.headlineLarge,
            )
            Text(
                text = stringResource(R.string.diag_version, versionName),
                style = MaterialTheme.typography.bodyLarge,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            Text(stringResource(R.string.diag_hello, state.hello))
            Text(stringResource(R.string.diag_ffi_version, state.ffiVersion))
            Text(
                stringResource(
                    R.string.diag_secrets_backend,
                    state.secretsBackend ?: stringResource(R.string.diag_pending),
                ),
            )
            Button(onClick = onPing, enabled = !state.pinging) {
                Text(stringResource(R.string.diag_ping))
            }
            Text(
                stringResource(
                    R.string.diag_connection_states,
                    state.connectionStates.joinToString(" → ") { it.name },
                ),
            )
            Text(
                stringResource(
                    R.string.diag_ping_result,
                    state.pingResult ?: stringResource(R.string.diag_pending),
                ),
            )
        }
    }
}

@Preview(showBackground = true)
@Composable
private fun DiagnosticsScreenPreview() {
    RustketTheme {
        DiagnosticsScreen(
            versionName = "0.0.0",
            state = DiagnosticsState(
                hello = "Hello, Android, from Rustket 0.0.0",
                ffiVersion = "0.0.0",
                secretsBackend = "PLATFORM",
                connectionStates = listOf(ConnectionState.CONNECTING, ConnectionState.ONLINE),
                pingResult = "pong",
            ),
            onPing = {},
        )
    }
}
