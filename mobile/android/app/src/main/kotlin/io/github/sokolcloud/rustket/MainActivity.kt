package io.github.sokolcloud.rustket

import android.content.ActivityNotFoundException
import android.content.Intent
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.browser.customtabs.CustomTabsIntent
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
import androidx.core.net.toUri
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.lifecycleScope
import androidx.lifecycle.repeatOnLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import io.github.sokolcloud.rustket.app.LinkGate
import io.github.sokolcloud.rustket.app.text
import io.github.sokolcloud.rustket.ffi.ConnectionState
import io.github.sokolcloud.rustket.ui.AppShell
import io.github.sokolcloud.rustket.ui.RustketTheme
import kotlinx.coroutines.launch

class MainActivity : ComponentActivity() {
    private val core get() = (application as RustketApp).core

    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge()
        super.onCreate(savedInstanceState)
        takeLink(intent, restored = savedInstanceState != null)
        lifecycleScope.launch {
            repeatOnLifecycle(Lifecycle.State.STARTED) {
                core.browserOpens.collect { open ->
                    // A URL that waited while the app was in the background opens only if its
                    // login is still pending.
                    if (core.stillOpens(open)) openInBrowser(open.url)
                }
            }
        }
        setContent {
            RustketTheme {
                AppShell(core) {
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

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        takeLink(intent, restored = false)
    }

    /**
     * Hands a `rocketchat://` link to the core once ([LinkGate]) and replaces the activity's
     * intent with a copy that no longer carries it.
     */
    private fun takeLink(intent: Intent, restored: Boolean) {
        val link = LinkGate.linkToHandle(
            action = intent.action,
            scheme = intent.data?.scheme,
            data = intent.dataString,
            flags = intent.flags,
            handled = intent.getBooleanExtra(LinkGate.EXTRA_HANDLED, false),
            restored = restored,
        )
        if (link != null) core.handleLink(link)
        if (intent.data != null) {
            setIntent(Intent(intent).setData(null).putExtra(LinkGate.EXTRA_HANDLED, true))
        }
    }

    /** Opens a browser login in a Custom Tab; its return comes back as a `rocketchat://` intent. */
    private fun openInBrowser(url: String) {
        try {
            CustomTabsIntent.Builder().setShowTitle(true).build().launchUrl(this, url.toUri())
        } catch (_: ActivityNotFoundException) {
            core.post(text("mobile.login.no_browser"))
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
