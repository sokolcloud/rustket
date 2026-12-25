package io.github.sokolcloud.rustket.ui

import android.content.ActivityNotFoundException
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.age.PlayStore
import io.github.sokolcloud.rustket.app.AgeReason
import io.github.sokolcloud.rustket.app.AgeState
import io.github.sokolcloud.rustket.app.AgeTexts
import io.github.sokolcloud.rustket.app.AppCore
import io.github.sokolcloud.rustket.ffi.LegalLinks
import io.github.sokolcloud.rustket.ffi.LocalizedText
import kotlinx.coroutines.launch

/**
 * The window while the age check keeps the app closed for [why]
 * ([io.github.sokolcloud.rustket.app.Screen.AgeClosed]; mobile/android/README.md, "Age check"):
 * alone, as the terms' window is, and without the app's messages, which can name a room.
 */
@Composable
fun AgeWindow(core: AppCore, why: AgeReason) {
    val state by core.age.collectAsStateWithLifecycle()
    AgeWindow(state, why, core.legalLinks, onAgain = core::checkAge)
}

@Composable
internal fun AgeWindow(state: AgeState, why: AgeReason, links: LegalLinks, onAgain: () -> Unit) {
    val snackbar = remember { SnackbarHostState() }
    val scope = rememberCoroutineScope()
    val texts = LocalTexts.current
    val tell: (LocalizedText) -> Unit = remember(texts) { { said -> scope.launch { snackbar.showSnackbar(texts.resolve(said)) } } }
    val opener = rememberLinksOut(tell)
    val context = LocalContext.current
    // Not saved: a saved state must not tell that the app was closed, nor why. The other reason is
    // another text, read from its top.
    val scroll = remember(why) { ScrollState(0) }
    Scaffold(
        modifier = Modifier.namedPane(tr(AgeTexts.title(why))),
        contentWindowInsets = WindowInsets.safeDrawing,
        snackbarHost = { SnackbarHost(snackbar) },
    ) { padding ->
        ScreenColumn(padding, scroll) {
            // The keyboard reads them to their end at a large font.
            Column(Modifier.keyScroll(scroll) { scroll.viewportSize }, verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Text(
                    tr(AgeTexts.title(why)),
                    style = MaterialTheme.typography.headlineSmall,
                    modifier = Modifier.semantics { heading() },
                )
                for (line in AgeTexts.body(why, PlayStore.NAME)) Text(tr(line), style = MaterialTheme.typography.bodyLarge)
                Text(tr(AgeTexts.privacy(PlayStore.NAME)), style = MaterialTheme.typography.bodyMedium)
            }
            // One group: the two links stand directly under each other (each keeps its touch target).
            Column {
                TextButton(onClick = { opener.open(links.privacy) }) { Text(str(R.string.legal_privacy)) }
                TextButton(onClick = { opener.open(links.support) }) { Text(str(R.string.legal_support)) }
            }
            if (state.failed) ErrorLine(tr(AgeTexts.failed(PlayStore.NAME)))
            if (state.unchanged) {
                Text(
                    str(R.string.mobile_age_unchanged),
                    style = MaterialTheme.typography.bodyMedium,
                    modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                )
            }
            SubmitButton(
                label = tr(AgeTexts.open(PlayStore.NAME)),
                busyLabel = "",
                busy = false,
                enabled = true,
                onClick = {
                    // The store installed the app, so the app may see it; else its page of the app.
                    val store = context.packageManager.getLaunchIntentForPackage(PlayStore.PACKAGE)
                    val opened = try {
                        store?.let(context::startActivity) != null
                    } catch (_: ActivityNotFoundException) {
                        false
                    }
                    if (!opened) opener.open(PlayStore.page(context.packageName))
                },
                modifier = Modifier.fillMaxWidth(),
            )
            SubmitButton(
                label = str(R.string.mobile_age_again),
                busyLabel = str(R.string.mobile_age_checking),
                busy = state.checking,
                enabled = true,
                onClick = onAgain,
                modifier = Modifier.fillMaxWidth(),
                outlined = true,
            )
        }
    }
}
