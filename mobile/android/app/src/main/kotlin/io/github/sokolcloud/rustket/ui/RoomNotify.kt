package io.github.sokolcloud.rustket.ui

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.app.AccountEntry
import io.github.sokolcloud.rustket.app.NotifyRules
import io.github.sokolcloud.rustket.app.RoomDetailsModel
import io.github.sokolcloud.rustket.app.StatusText
import io.github.sokolcloud.rustket.ffi.PhoneAlert
import io.github.sokolcloud.rustket.ffi.RoomNotifications
import io.github.sokolcloud.rustket.ffi.RoomNotificationsChanges

/**
 * A room's notification settings ([io.github.sokolcloud.rustket.app.PanelKind.NOTIFICATIONS]), by
 * the model of its details: each change is shown at once and sent by itself. Without a connection
 * they stand as known, disabled, with the reason above.
 */
@Composable
fun NotifyScreen(entry: AccountEntry, model: RoomDetailsModel, padding: PaddingValues) {
    val state by model.state.collectAsStateWithLifecycle()
    val timed by entry.timed.collectAsStateWithLifecycle()
    val shown = state.notifications
    ScreenColumn(padding) {
        val error = state.error
        when {
            shown != null -> NotifySettings(shown, StatusText.online(timed.snapshot), model::notify)
            // The user is not in the room any more.
            state.details != null -> ErrorLine(str(R.string.room_panel_not_member))
            error != null -> {
                ErrorLine(tr(error))
                TextButton(onClick = model::reload, modifier = Modifier.heightIn(min = 48.dp)) { Text(str(R.string.login_retry)) }
            }
            else -> LoadingRing()
        }
    }
}

/** The switches and the choice for phones, each telling [onChange] the one field it changes. */
@Composable
internal fun NotifySettings(n: RoomNotifications, online: Boolean, onChange: (RoomNotificationsChanges) -> Unit) {
    if (!online) {
        Text(
            str(R.string.mobile_invite_not_connected),
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
        )
    }
    SettingSwitch(str(R.string.mobile_room_notify_on), str(R.string.mobile_room_notify_on_hint), n.on, online) { onChange(RoomNotificationsChanges(on = it)) }
    HorizontalDivider()
    Column {
        ChoiceHeading(str(R.string.mobile_room_notify_phones), 0.dp)
        Column(Modifier.selectableGroup()) {
            for (level in NotifyRules.LEVELS) {
                RadioLine(levelLabel(level, n.phonesDefault), n.phones == level, 0.dp, enabled = online) { onChange(RoomNotificationsChanges(phones = level)) }
            }
        }
    }
    HorizontalDivider()
    SettingSwitch(str(R.string.room_panel_mute_group_mentions), null, n.muteGroupMentions, online) { onChange(RoomNotificationsChanges(muteGroupMentions = it)) }
    SettingSwitch(str(R.string.room_panel_show_counter), null, n.showCounter, online) { onChange(RoomNotificationsChanges(showCounter = it)) }
    SettingSwitch(str(R.string.room_panel_show_mentions), null, n.showMentions, online) { onChange(RoomNotificationsChanges(showMentions = it)) }
}

/** A level's name; of the default also what it means now, where that is known. */
@Composable
private fun levelLabel(level: PhoneAlert, default: PhoneAlert?): String =
    if (level == PhoneAlert.DEFAULT && default != null) str(R.string.mobile_room_notify_default_now, tr(NotifyRules.level(default))) else tr(NotifyRules.level(level))
