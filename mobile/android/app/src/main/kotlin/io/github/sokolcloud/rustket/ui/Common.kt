package io.github.sokolcloud.rustket.ui

import androidx.annotation.StringRes
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.l10n.TextResolver
import io.github.sokolcloud.rustket.l10n.textResolver
import kotlinx.coroutines.delay

val LocalTexts = staticCompositionLocalOf<TextResolver> { error("no TextResolver provided") }

/** Provides the resolver of the generated strings, one per configuration. */
@Composable
fun ProvideTexts(content: @Composable () -> Unit) {
    val context = LocalContext.current
    val resolver = remember(context) { textResolver(context) }
    CompositionLocalProvider(LocalTexts provides resolver, content = content)
}

/** A text of the logic layer, in the user's language. */
@Composable
fun tr(text: LocalizedText): String = LocalTexts.current.resolve(text)

/**
 * A generated string. Always formatted, also without arguments: the generated files escape a
 * literal `%` as `%%`.
 */
@Composable
fun str(@StringRes id: Int, vararg args: Any): String = stringResource(id, *args)

/**
 * A screen's scrolling column: inside the bars, above the keyboard, at most 560 dp wide; [scroll]
 * held by the caller when the place must outlive the screen.
 */
@Composable
fun ScreenColumn(padding: PaddingValues, scroll: ScrollState = rememberScrollState(), content: @Composable ColumnScope.() -> Unit) {
    Box(
        modifier = Modifier
            .fillMaxSize()
            .padding(padding)
            .consumeWindowInsets(padding)
            .imePadding(),
        contentAlignment = Alignment.TopCenter,
    ) {
        Column(
            modifier = Modifier
                .widthIn(max = 560.dp)
                .fillMaxWidth()
                .verticalScroll(scroll)
                .padding(horizontal = 24.dp, vertical = 16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
            content = content,
        )
    }
}

@Composable
fun Progress(label: String) {
    Row(verticalAlignment = Alignment.CenterVertically) {
        CircularProgressIndicator(modifier = Modifier.size(20.dp), strokeWidth = 2.dp)
        Text(label, modifier = Modifier.padding(start = 12.dp), style = MaterialTheme.typography.bodyMedium)
    }
}

/** An error; a screen reader announces it when it appears or changes. */
@Composable
fun ErrorLine(text: String) {
    Text(
        text,
        color = MaterialTheme.colorScheme.error,
        style = MaterialTheme.typography.bodyMedium,
        modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
    )
}

/**
 * [clock] read every [periodMs] while the screen is resumed and [enabled] (for countdowns);
 * otherwise the time of the last read.
 */
@Composable
fun rememberNow(clock: () -> Long, enabled: Boolean, periodMs: Long = 1_000): Long {
    var now by remember { mutableLongStateOf(clock()) }
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    LaunchedEffect(enabled, lifecycle, periodMs) {
        now = clock()
        if (!enabled) return@LaunchedEffect
        lifecycle.repeatOnLifecycle(Lifecycle.State.RESUMED) {
            while (true) {
                now = clock()
                delay(periodMs)
            }
        }
    }
    return now
}
