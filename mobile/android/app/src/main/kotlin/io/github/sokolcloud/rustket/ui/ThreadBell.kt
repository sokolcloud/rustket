package io.github.sokolcloud.rustket.ui

import androidx.compose.foundation.layout.Box
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.IconToggleButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.sokolcloud.rustket.app.AppCore
import io.github.sokolcloud.rustket.app.Bell
import io.github.sokolcloud.rustket.app.Screen
import io.github.sokolcloud.rustket.app.ThreadRules
import io.github.sokolcloud.rustket.ffi.FollowState

/** The thread screen's bell in the top bar, while the facade offers one ([ThreadRules.bell]). */
@Composable
fun ThreadBellAction(core: AppCore, screen: Screen.Thread) {
    val session by core.threadSession.collectAsStateWithLifecycle()
    val s = session?.takeIf { it.thread == screen.key } ?: return
    val info = s.timeline.collectAsStateWithLifecycle().value?.thread
    val busy by s.actions.following.collectAsStateWithLifecycle()
    val bell = ThreadRules.bell(info, busy) ?: return
    BellButton(bell, onFollow = s::followThread)
}

/**
 * A bell as the snapshot says ([bell]): "Following" or "Not following" as its state, a tap asks
 * for the other ([onFollow]); for an unknown state neither is drawn and a tap offers both in a
 * menu. Off while a call is under way (no change before the snapshot shows it).
 */
@Composable
fun BellButton(bell: Bell, onFollow: (Boolean) -> Unit) {
    val name = tr(ThreadRules.bellName())
    val label = bell.label?.let { tr(it) }
    if (label != null) {
        val following = bell.state == FollowState.FOLLOWING
        IconToggleButton(
            checked = following,
            onCheckedChange = { onFollow(it) },
            enabled = !bell.busy,
            modifier = Modifier.semantics {
                contentDescription = name
                stateDescription = label
            },
        ) {
            Icon(if (following) AppIcons.Bell else AppIcons.BellSilent, contentDescription = null)
        }
        return
    }
    var open by remember { mutableStateOf(false) }
    Box {
        IconButton(onClick = { open = true }, enabled = !bell.busy) {
            Icon(AppIcons.BellUnknown, contentDescription = name)
        }
        DropdownMenu(expanded = open, onDismissRequest = { open = false }) {
            for (on in bell.choices) {
                DropdownMenuItem(
                    text = { Text(tr(ThreadRules.followAction(on))) },
                    leadingIcon = { Icon(if (on) AppIcons.Bell else AppIcons.BellSilent, contentDescription = null) },
                    onClick = {
                        open = false
                        onFollow(on)
                    },
                )
            }
        }
    }
}
