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
import androidx.compose.runtime.CompositionLocalProvider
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
import io.github.sokolcloud.rustket.app.DraftRules
import io.github.sokolcloud.rustket.app.LinkGate
import io.github.sokolcloud.rustket.app.OpenRoom
import io.github.sokolcloud.rustket.app.OpenThread
import io.github.sokolcloud.rustket.app.SavedEdit
import io.github.sokolcloud.rustket.app.SavedNav
import io.github.sokolcloud.rustket.app.text
import io.github.sokolcloud.rustket.ffi.ConnectionState
import io.github.sokolcloud.rustket.ui.AppShell
import io.github.sokolcloud.rustket.ui.LocalPictures
import io.github.sokolcloud.rustket.ui.RustketTheme
import kotlinx.coroutines.launch

class MainActivity : ComponentActivity() {
    private val app get() = application as RustketApp
    private val core get() = app.core

    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge()
        super.onCreate(savedInstanceState)
        // After the process was killed in the background: back to the screen the user left.
        savedInstanceState?.let { state ->
            val nav = readNav(state)
            core.restoreNav(nav)
            // The text typed in the room that was open (kept over the process's death).
            val draft = state.getString(KEY_DRAFT)
            if (nav.room != null && draft != null) core.restoreDraft(nav.room, draft)
            val quotes = DraftRules.quotesFromSavedState(
                state.getStringArray(KEY_QUOTE_IDS),
                state.getStringArray(KEY_QUOTE_AUTHORS),
                state.getStringArray(KEY_QUOTE_EXCERPTS),
            )
            if (nav.room != null) core.restoreQuotes(nav.room, quotes)
            // A message being edited there, after its draft and quotes (they go aside).
            val editId = state.getString(KEY_EDIT_ID)
            val editText = state.getString(KEY_EDIT_TEXT)
            if (nav.room != null && editId != null && editText != null) {
                val edit = SavedEdit(editId, editText, state.getBoolean(KEY_EDIT_CHANGED), state.getString(KEY_EDIT_EXCERPT).orEmpty())
                core.restoreEdit(nav.room, edit)
            }
        }
        takeLink(intent, restored = savedInstanceState != null)
        lifecycleScope.launch {
            // Resumed, not only started: a launch while the app is on its way to the background
            // is blocked by Android and would use the URL up; it waits for the return instead.
            repeatOnLifecycle(Lifecycle.State.RESUMED) {
                core.browserOpens.collect { open ->
                    // A URL that waited while the app was in the background opens only if its
                    // login is still pending.
                    if (core.stillOpens(open)) openInBrowser(open.url)
                }
            }
        }
        setContent {
            RustketTheme {
                CompositionLocalProvider(LocalPictures provides app.pictures) {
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
    }

    override fun onSaveInstanceState(outState: Bundle) {
        super.onSaveInstanceState(outState)
        // Ids: the workspace, the room on screen, the account screen.
        val nav = SavedNav.of(core.nav.value)
        outState.putString(KEY_SELECTED, nav.selected)
        outState.putString(KEY_ROOM_SERVER, nav.room?.serverId)
        outState.putString(KEY_ROOM, nav.room?.rid)
        outState.putString(KEY_ACCOUNT, nav.accountScreen)
        // The thread over the room: the message it was opened by (its draft is the facade's).
        outState.putString(KEY_THREAD, nav.thread?.id)
        // The one piece of user text kept: an unsent draft (losing it is worse), up to a size
        // the saved state can carry.
        outState.putString(KEY_DRAFT, DraftRules.forSavedState(nav.room?.let(core::draft)))
        // And what it quotes, so that a restored draft does not lose the quote it answers.
        val quotes = DraftRules.quotesForSavedState(nav.room?.let(core::quotes).orEmpty())
        if (quotes.isNotEmpty()) {
            outState.putStringArray(KEY_QUOTE_IDS, quotes.map { it.id }.toTypedArray())
            outState.putStringArray(KEY_QUOTE_AUTHORS, quotes.map { it.author }.toTypedArray())
            outState.putStringArray(KEY_QUOTE_EXCERPTS, quotes.map { it.excerpt }.toTypedArray())
        }
        // A message being edited, whole or not at all (a cut text saved would cut the message).
        nav.room?.let(core::edit)?.let { edit ->
            outState.putString(KEY_EDIT_ID, edit.id)
            outState.putString(KEY_EDIT_TEXT, edit.text)
            outState.putBoolean(KEY_EDIT_CHANGED, edit.changed)
            outState.putString(KEY_EDIT_EXCERPT, edit.excerpt)
        }
    }

    private fun readNav(state: Bundle): SavedNav {
        val server = state.getString(KEY_ROOM_SERVER)
        val rid = state.getString(KEY_ROOM)
        val thread = state.getString(KEY_THREAD)
        return SavedNav(
            selected = state.getString(KEY_SELECTED),
            room = if (server != null && rid != null) OpenRoom(server, rid) else null,
            accountScreen = state.getString(KEY_ACCOUNT),
            thread = if (server != null && rid != null && thread != null) OpenThread(server, rid, thread) else null,
        )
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

private const val KEY_SELECTED = "nav.selected"
private const val KEY_ROOM_SERVER = "nav.room.server"
private const val KEY_ROOM = "nav.room.rid"
private const val KEY_ACCOUNT = "nav.account"
private const val KEY_THREAD = "nav.thread"
private const val KEY_DRAFT = "nav.room.draft"
private const val KEY_QUOTE_IDS = "nav.room.quote_ids"
private const val KEY_QUOTE_AUTHORS = "nav.room.quote_authors"
private const val KEY_QUOTE_EXCERPTS = "nav.room.quote_excerpts"
private const val KEY_EDIT_ID = "nav.room.edit_id"
private const val KEY_EDIT_TEXT = "nav.room.edit_text"
private const val KEY_EDIT_CHANGED = "nav.room.edit_changed"
private const val KEY_EDIT_EXCERPT = "nav.room.edit_excerpt"
