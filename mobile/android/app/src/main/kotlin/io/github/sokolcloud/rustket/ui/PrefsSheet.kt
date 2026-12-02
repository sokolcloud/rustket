package io.github.sokolcloud.rustket.ui

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.app.NameMode
import io.github.sokolcloud.rustket.app.PrefsRules
import io.github.sokolcloud.rustket.ffi.RoomListPrefs
import io.github.sokolcloud.rustket.ffi.RoomSort

/** How the room list is shown (shared by every account); each change applies at once. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun PrefsSheet(prefs: RoomListPrefs, onChange: (RoomListPrefs) -> Unit, onDismiss: () -> Unit) {
    ModalBottomSheet(onDismissRequest = onDismiss) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .navigationBarsPadding()
                .padding(bottom = 16.dp),
        ) {
            Heading(str(R.string.mobile_rooms_view_title))
            SwitchLine(str(R.string.settings_group_by_type), prefs.groupByType) {
                onChange(prefs.copy(groupByType = it))
            }
            SwitchLine(str(R.string.settings_unread_on_top), prefs.unreadOnTop) {
                onChange(prefs.copy(unreadOnTop = it))
            }
            HorizontalDivider(modifier = Modifier.padding(vertical = 8.dp))
            Heading(str(R.string.sidebar_menu_sort))
            Column(Modifier.selectableGroup()) {
                for (sort in RoomSort.entries) {
                    RadioLine(tr(PrefsRules.sortText(sort)), prefs.sort == sort) {
                        onChange(PrefsRules.withSort(prefs, sort))
                    }
                }
            }
            HorizontalDivider(modifier = Modifier.padding(vertical = 8.dp))
            Heading(str(R.string.settings_names))
            val mode = PrefsRules.nameMode(prefs.realNames)
            Column(Modifier.selectableGroup()) {
                for (m in NameMode.entries) {
                    RadioLine(tr(PrefsRules.nameText(m)), mode == m) { onChange(PrefsRules.withNames(prefs, m)) }
                }
            }
        }
    }
}

@Composable
private fun Heading(text: String) {
    Text(
        text,
        style = MaterialTheme.typography.titleSmall,
        color = MaterialTheme.colorScheme.primary,
        modifier = Modifier.padding(horizontal = 24.dp, vertical = 8.dp).semantics { heading() },
    )
}

@Composable
private fun SwitchLine(label: String, checked: Boolean, onChange: (Boolean) -> Unit) {
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier
            .fillMaxWidth()
            .toggleable(value = checked, role = Role.Switch, onValueChange = onChange)
            .padding(horizontal = 24.dp, vertical = 12.dp),
    ) {
        Text(label, style = MaterialTheme.typography.bodyLarge, modifier = Modifier.weight(1f))
        Spacer(Modifier.width(16.dp))
        Switch(checked = checked, onCheckedChange = null)
    }
}

@Composable
private fun RadioLine(label: String, selected: Boolean, onSelect: () -> Unit) {
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier
            .fillMaxWidth()
            .selectable(selected = selected, role = Role.RadioButton, onClick = onSelect)
            .padding(horizontal = 24.dp)
            .height(48.dp),
    ) {
        RadioButton(selected = selected, onClick = null)
        Spacer(Modifier.width(16.dp))
        Text(label, style = MaterialTheme.typography.bodyLarge)
    }
}
