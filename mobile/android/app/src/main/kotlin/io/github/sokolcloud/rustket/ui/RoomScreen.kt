package io.github.sokolcloud.rustket.ui

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.app.AppCore
import io.github.sokolcloud.rustket.app.RoomScreenState
import io.github.sokolcloud.rustket.app.RowRules
import io.github.sokolcloud.rustket.app.Screen

/** The room's screen in this version: no messages yet, no `Room` handle opened. */
@Composable
fun RoomScreen(core: AppCore, screen: Screen.Room, state: RoomScreenState, padding: PaddingValues) {
    when (state) {
        is RoomScreenState.Shown -> ScreenColumn(padding) {
            Text(
                str(R.string.mobile_room_later),
                style = MaterialTheme.typography.bodyLarge,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        RoomScreenState.Waiting -> ScreenColumn(padding) { Progress(str(R.string.app_loading_rooms)) }
        // Left or deleted meanwhile: back to the list.
        RoomScreenState.Gone -> LaunchedEffect(screen) { core.back(screen) }
    }
}

/** The room's top bar title: avatar, name and kind. */
@Composable
fun RoomTitle(core: AppCore, serverId: String, state: RoomScreenState) {
    val row = (state as? RoomScreenState.Shown)?.row ?: return
    val kind = RowRules.kind(row.kind)
    Row(verticalAlignment = Alignment.CenterVertically) {
        Avatar(serverId, row.avatarUrl, row.name, kind, 36.dp, core.clock)
        Spacer(Modifier.width(12.dp))
        Column {
            Text(row.name, maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.titleMedium)
            Row(verticalAlignment = Alignment.CenterVertically) {
                Icon(
                    AppIcons.kind(kind),
                    contentDescription = null,
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.size(12.dp),
                )
                Spacer(Modifier.width(4.dp))
                Text(
                    tr(RowRules.kindText(kind)),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                )
            }
        }
    }
}
