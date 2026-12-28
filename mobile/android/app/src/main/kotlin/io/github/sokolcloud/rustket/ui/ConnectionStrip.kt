package io.github.sokolcloud.rustket.ui

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.app.AccountEntry
import io.github.sokolcloud.rustket.app.AppCore
import io.github.sokolcloud.rustket.app.LargeFont
import io.github.sokolcloud.rustket.app.ListRules
import io.github.sokolcloud.rustket.app.SavedText
import io.github.sokolcloud.rustket.app.SpokenRules
import io.github.sokolcloud.rustket.app.StatusLine
import io.github.sokolcloud.rustket.app.TimedSnapshot
import io.github.sokolcloud.rustket.ffi.Connection
import io.github.sokolcloud.rustket.ffi.SyncStatus
import kotlinx.coroutines.delay

/**
 * The strip while the session is not online (or a sync waits to retry): what the account screen
 * says, with the countdown and "Retry now", and whether saved data is on screen (docs/mobile.md,
 * "Offline cache"). [savedRows]: the screen's timeline shows saved rows. [onlySaved]: drawn only
 * while it has a saved line (the room screen, which has no connection strip otherwise).
 */
@Composable
fun ConnectionStrip(core: AppCore, entry: AccountEntry, timed: TimedSnapshot, savedRows: Boolean = false, onlySaved: Boolean = false) {
    val snapshot = timed.snapshot
    val formats = rememberRoomFormats()
    val label = snapshot.savedData?.atMs?.let { SavedText.label(it, formats.today, formats.zone, formats.time, formats.stamp) }
    val saved = SavedText.line(snapshot, savedRows, label)
    val delayMs = ListRules.stripDelayMs(snapshot, saved)
    // Since when the strip has had something to say, without a break.
    val offline = ListRules.strip(snapshot, 0, saved, onlySaved).isNotEmpty()
    val since = remember(offline) { core.clock() }
    val counting = offline && ((snapshot.connection as? Connection.Reconnecting)?.retryInMs != null || snapshot.sync is SyncStatus.Retrying)
    val waiting = offline && delayMs > 0
    val now = rememberNow(core.clock, enabled = counting || waiting, periodMs = if (waiting && !counting) 250 else 1_000)
    val lines = ListRules.strip(snapshot, (now - timed.receivedAtMs).coerceAtLeast(0), saved, onlySaved)
    // The delay is measured on the clock read now: `now` is refreshed only while it ticks, and a
    // state without a delay must not wait for a tick that never comes.
    if (lines.isEmpty() || delayMs > 0 && core.clock() - since < delayMs) return
    Surface(color = MaterialTheme.colorScheme.secondaryContainer, modifier = Modifier.fillMaxWidth()) {
        Column(modifier = Modifier.padding(horizontal = 16.dp, vertical = 6.dp)) {
            for (line in lines) {
                if (line.retry && LargeFont.wraps(LocalDensity.current.fontScale)) {
                    // The button goes under a sentence that needs the width, at the end side.
                    FlowRow(itemVerticalAlignment = Alignment.CenterVertically, modifier = Modifier.fillMaxWidth()) {
                        Sentence(line)
                        // Its whole text decides whether it fits beside the sentence.
                        Box(contentAlignment = Alignment.CenterEnd, modifier = Modifier.weight(1f)) {
                            RetryButton(core, entry, Modifier.width(IntrinsicSize.Max))
                        }
                    }
                } else {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Sentence(line, Modifier.weight(1f))
                        if (line.retry) RetryButton(core, entry)
                    }
                }
            }
        }
    }
}

@Composable
private fun Sentence(line: StatusLine, modifier: Modifier = Modifier) {
    // In the middle, as the button is: a shorter sentence stands together with its detail.
    Box(modifier, contentAlignment = Alignment.CenterStart) {
        // Holds the room of the reason that joins the sentence at the second attempt.
        line.textRoom?.let { Words(tr(it), line, Modifier.alpha(0f).clearAndSetSemantics {}) }
        Words(tr(line.text), line)
    }
}

@Composable
private fun Words(sentence: String, line: StatusLine, modifier: Modifier = Modifier) {
    Column(modifier) {
        Text(
            sentence,
            style = MaterialTheme.typography.bodyMedium,
            maxLines = LargeFont.stripLines(LocalDensity.current.fontScale),
            overflow = TextOverflow.Ellipsis,
        )
        line.detail?.let { detail ->
            Box {
                // Holds the room of the longest countdown: the strip has one height from try to try.
                line.detailRoom?.let { Text(tr(it), style = MaterialTheme.typography.bodySmall, modifier = Modifier.alpha(0f).clearAndSetSemantics {}) }
                Text(tr(detail), style = MaterialTheme.typography.bodySmall)
            }
        }
    }
}

/**
 * "Retry now" of the strip and the account screen; "Connecting…" is said at once, also when the state does not change.
 * [onTap]: another page's, which says itself how the try ended; [ConnectionSay] then says nothing of the tap.
 */
@Composable
internal fun RetryButton(core: AppCore, entry: AccountEntry, modifier: Modifier = Modifier, onTap: (() -> Unit)? = null) {
    val say = rememberSay()
    val connecting = str(R.string.connection_connecting)
    TextButton(
        onClick = {
            onTap?.invoke()
            core.reconnect(entry.serverId)
            if (onTap == null) entry.connectionSaid.tapped()
            say(connecting)
        },
        modifier = modifier,
    ) { Text(str(R.string.connection_retry)) }
}

/**
 * Says the account's connection to a screen reader, once a change has held as long as the strip
 * waits ([ConnectionSaid]). The one voice of the connection: the
 * strip and the account screen are silent. One per account on screen.
 */
@Composable
internal fun ConnectionSay(entry: AccountEntry, timed: TimedSnapshot) {
    val said = entry.connectionSaid
    val taps by said.taps.collectAsStateWithLifecycle()
    val say = rememberSay()
    val texts = LocalTexts.current
    val key = remember(said, timed.snapshot, taps) { said.key(timed.snapshot) }
    LaunchedEffect(said, key) {
        delay(key.waitMs ?: return@LaunchedEffect)
        if (said.next(key)) key.text?.let { say(texts.resolve(it)) }
    }
}
