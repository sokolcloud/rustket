package io.github.sokolcloud.rustket.ui

import android.os.SystemClock
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.LocalTextStyle
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Modifier
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.DialogProperties
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.repeatOnLifecycle
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.app.AccountEntry
import io.github.sokolcloud.rustket.app.AppCore
import io.github.sokolcloud.rustket.app.ButtonRules
import io.github.sokolcloud.rustket.app.ConfirmGate
import io.github.sokolcloud.rustket.app.LargeFont
import io.github.sokolcloud.rustket.app.LinkRoute
import io.github.sokolcloud.rustket.app.QuestionRules
import io.github.sokolcloud.rustket.app.UnsentKinds
import io.github.sokolcloud.rustket.ffi.AccountConfirmation
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.delay

/**
 * A dialog's text that scrolls where it does not fit (landscape, a large font): all of it can be
 * read before a button is tapped, by touch or with the arrow and page keys, and the buttons stay on screen (the `text` slot of
 * `AlertDialog` takes what is left over them).
 */
@Composable
fun DialogText(spacing: Dp = 8.dp, content: @Composable ColumnScope.() -> Unit) {
    val scroll = rememberScrollState()
    Column(
        Modifier.keyScroll(scroll) { scroll.viewportSize }.verticalScroll(scroll),
        verticalArrangement = Arrangement.spacedBy(spacing),
        content = content,
    )
}

/** A dialog's title, smaller where a word is longer than its line: broken anywhere, it could not be read at once. */
@Composable
internal fun WholeWords(text: String) {
    val style = LocalTextStyle.current
    var by by remember(text, style) { mutableFloatStateOf(1f) }
    Text(
        text,
        style = style.copy(fontSize = style.fontSize * by, lineHeight = style.lineHeight * by),
        onTextLayout = { layout ->
            val ends = (0 until layout.lineCount - 1).map { layout.getLineEnd(it) }
            if (by > 0.5f && LargeFont.breaksWord(text, ends)) by *= 0.9f
        },
    )
}

/** Monotonic milliseconds for [QuestionYes] (a test gives its own). */
internal val LocalQuestionClock = staticCompositionLocalOf<() -> Long> { SystemClock::elapsedRealtime }

/**
 * The yes of a question that deletes, ends, leaves, resets, sends or discards something. It may come up
 * under a finger that is still tapping: until it has been there for [ButtonRules.REST_MS] a tap does
 * nothing, the question stays ([QuestionRules]). It looks as it does afterwards. [question]: what is
 * asked; another one in the same place rests anew.
 */
@Composable
internal fun QuestionYes(question: Any, onClick: () -> Unit, enabled: Boolean = true, content: @Composable RowScope.() -> Unit) {
    val clock = LocalQuestionClock.current
    val since = remember(question) { clock() }
    TextButton(onClick = { if (QuestionRules.counts(clock() - since)) onClick() }, enabled = enabled, content = content)
}

/**
 * The time [gate] is asked with for [id], now and once its wait is over: the wait starts when this
 * is shown with the app in front, and anew after the app was behind. A tap asks the gate again.
 */
@Composable
internal fun gateClock(gate: ConfirmGate, id: ULong, clock: () -> Long): Long {
    var now by remember(gate) { mutableLongStateOf(clock()) }
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    LaunchedEffect(gate, id, lifecycle) {
        lifecycle.repeatOnLifecycle(Lifecycle.State.RESUMED) {
            try {
                gate.shown(id, clock())
                while (true) {
                    now = clock()
                    val wait = gate.msUntilEnabled(id, now)
                    if (wait == 0L) break
                    delay(wait)
                }
                awaitCancellation()
            } finally {
                gate.hidden()
                now = clock()
            }
        }
    }
    return now
}

/** Each touch on this, a disabled button's included, starts the wait of [gate] again while it waits. */
internal fun Modifier.touchesRestart(gate: ConfirmGate, clock: () -> Long): Modifier = pointerInput(gate) {
    awaitEachGesture {
        awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Initial)
        gate.touched(clock())
    }
}

/**
 * "Sign in as …?" for a confirmation of the account's state. Accept works only after the
 * dialog has been on screen with the app in front for [ConfirmGate.DEFAULT_DELAY_MS]; a tap
 * outside does nothing, back refuses.
 */
@Composable
fun ConfirmDialog(core: AppCore, entry: AccountEntry, confirmation: AccountConfirmation) {
    val gate = remember { ConfirmGate() }
    val now = gateClock(gate, confirmation.id, core.clock)
    // A login call of this account in flight (this answer included) locks both buttons.
    val inFlight by entry.inFlight.collectAsStateWithLifecycle()
    val answering = inFlight > 0
    val enabled = gate.acceptButtonEnabled(confirmation.id, now, answering)
    fun answer(accept: Boolean) {
        if (!gate.takesAnswer(accept, confirmation.id, core.clock(), answering)) return
        core.confirmAccount(entry.serverId, confirmation.id, accept)
    }
    AlertDialog(
        onDismissRequest = { answer(false) },
        properties = DialogProperties(dismissOnClickOutside = false),
        title = { Text(str(R.string.deeplink_confirm_title)) },
        text = {
            DialogText {
                Text(str(R.string.deeplink_confirm_question), style = MaterialTheme.typography.bodyLarge)
                // Always there: the other name is free text of whoever owns the account.
                Text(str(R.string.mobile_confirm_username, confirmation.username ?: "—"))
                confirmation.name?.let { Text(str(R.string.deeplink_confirm_display_name, it)) }
                Text(str(R.string.mobile_confirm_server, entry.info.url))
                Text(
                    str(R.string.mobile_confirm_warning),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.error,
                )
            }
        },
        confirmButton = {
            TextButton(onClick = { answer(true) }, enabled = enabled) { Text(str(R.string.deeplink_confirm_sign_in)) }
        },
        dismissButton = {
            TextButton(onClick = { answer(false) }, enabled = !answering) { Text(str(R.string.app_cancel)) }
        },
    )
}

/** [unsent]: what was typed and picked for it goes too. */
@Composable
fun RemoveServerDialog(label: String, unsent: UnsentKinds?, onConfirm: () -> Unit, onDismiss: () -> Unit) {
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(str(R.string.app_remove_title)) },
        text = {
            DialogText {
                Text(str(R.string.app_remove_body, label))
                if (unsent != null) Text(tr(unsent.sentence()))
            }
        },
        confirmButton = { QuestionYes(label, onClick = onConfirm) { Text(str(R.string.app_remove_confirm)) } },
        dismissButton = { TextButton(onClick = onDismiss) { Text(str(R.string.app_cancel)) } },
    )
}

@Composable
fun WarningDialog(warning: LinkRoute.Warning, onDismiss: () -> Unit) {
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(tr(warning.title)) },
        text = { DialogText { Text(tr(warning.body)) } },
        confirmButton = { TextButton(onClick = onDismiss) { Text(str(R.string.app_close)) } },
    )
}
