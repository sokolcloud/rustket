package io.github.sokolcloud.rustket.ui

import android.content.ActivityNotFoundException
import android.content.Intent
import android.provider.Settings
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.selection.toggleable
import androidx.compose.material3.Card
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.app.AppCore
import io.github.sokolcloud.rustket.app.BuildLine
import io.github.sokolcloud.rustket.app.ClockRules
import io.github.sokolcloud.rustket.app.LanguageRules
import io.github.sokolcloud.rustket.app.PushSection
import io.github.sokolcloud.rustket.app.ThemeRules
import io.github.sokolcloud.rustket.ffi.AppLanguage
import io.github.sokolcloud.rustket.ffi.ClockMode
import io.github.sokolcloud.rustket.ffi.ThemeMode

/** The rows' side padding inside a group's card. */
private val INSET = 16.dp

/**
 * The app's settings (shared by every account and kept in the core's config), over the account
 * screen of [serverId]: Appearance (mode, language, time format), the room list's choices (the
 * view sheet's), the rule for marking rooms read, and About (the terms of use, the privacy
 * policy, support, the third-party notices, the diagnostics in debug builds, the build line).
 * Each change applies at once; a language makes the activity again in it.
 */
@Composable
fun AppSettingsScreen(core: AppCore, serverId: String, scroll: ScrollState, padding: PaddingValues) {
    val settings by core.appSettings.collectAsStateWithLifecycle()
    val prefs by core.prefs.collectAsStateWithLifecycle()
    val readRule by core.markReadOnOpen.collectAsStateWithLifecycle()
    val push by core.pushSection.collectAsStateWithLifecycle(initialValue = null)
    ScreenColumn(padding, scroll) {
        Group(str(R.string.settings_appearance)) {
            ChoiceHeading(str(R.string.settings_mode), INSET)
            Column(Modifier.selectableGroup()) {
                for (mode in ThemeMode.entries) {
                    RadioLine(tr(ThemeRules.modeText(mode)), settings.theme == mode, INSET) { core.setThemeMode(mode) }
                }
            }
            HorizontalDivider(modifier = Modifier.padding(vertical = 8.dp))
            ChoiceHeading(str(R.string.settings_language), INSET)
            Column(Modifier.selectableGroup()) {
                for (language in AppLanguage.entries) {
                    RadioLine(tr(LanguageRules.nameText(language)), settings.language == language, INSET) { core.setLanguage(language) }
                }
            }
            HorizontalDivider(modifier = Modifier.padding(vertical = 8.dp))
            ChoiceHeading(str(R.string.account_pref_clock), INSET)
            Column(Modifier.selectableGroup()) {
                for (mode in ClockMode.entries) {
                    RadioLine(tr(ClockRules.modeText(mode)), settings.clock == mode, INSET) { core.setClock(mode) }
                }
            }
        }
        // The room list's and the read rule's values come from the core once it has started.
        prefs?.let { p ->
            Group(str(R.string.mobile_app_settings_room_list)) { RoomListChoices(p, core::setPrefs, INSET) }
        }
        readRule?.let { onOpen ->
            Group(str(R.string.mobile_app_settings_reading)) { ReadRule(onOpen, core::setMarkReadOnOpen) }
        }
        push?.let { section ->
            Group(str(R.string.settings_notifications)) { Notifications(section, core::setNotifications) }
        }
        Group(str(R.string.settings_about)) {
            LegalPages(core)
            TextButton(onClick = { core.openNotices(serverId) }, modifier = Modifier.padding(horizontal = 4.dp)) {
                Text(str(R.string.legal_third_party))
            }
            if (core.debug) {
                TextButton(onClick = { core.showDiagnostics(true) }, modifier = Modifier.padding(horizontal = 4.dp)) {
                    Text(str(R.string.diag_title))
                }
            }
            // Which build this is, for a tester to copy into a report.
            Selectable {
                Text(
                    BuildLine.text(core.versionName, core.revision),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.padding(horizontal = INSET, vertical = 8.dp),
                )
            }
        }
    }
}

/** A group of the screen: its name (a heading) over a card. */
@Composable
private fun Group(title: String, content: @Composable ColumnScope.() -> Unit) {
    Text(
        title,
        style = MaterialTheme.typography.titleMedium,
        modifier = Modifier.padding(top = 8.dp).semantics { heading() },
    )
    Card(modifier = Modifier.fillMaxWidth()) {
        Column(modifier = Modifier.padding(vertical = 8.dp), content = content)
    }
}

/**
 * The switch (decision 8 of the push brief), a line when this build cannot receive
 * notifications, a line and the system's settings of the app when it blocks them, and each
 * signed-in account's state in words.
 */
@Composable
private fun Notifications(section: PushSection, onChange: (Boolean) -> Unit) {
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier
            .fillMaxWidth()
            .toggleable(value = section.on, enabled = section.switchEnabled, role = Role.Switch, onValueChange = onChange)
            .heightIn(min = 48.dp)
            .padding(horizontal = INSET, vertical = 12.dp),
    ) {
        Text(str(R.string.mobile_push_switch), style = MaterialTheme.typography.bodyLarge, modifier = Modifier.weight(1f))
        Spacer(Modifier.width(16.dp))
        Switch(checked = section.on, onCheckedChange = null, enabled = section.switchEnabled)
    }
    section.notInBuild?.let { Caption(tr(it)) }
    section.blocked?.let { blocked ->
        Caption(tr(blocked))
        val context = LocalContext.current
        TextButton(
            onClick = {
                val intent = Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS).putExtra(Settings.EXTRA_APP_PACKAGE, context.packageName)
                try {
                    context.startActivity(intent)
                } catch (_: ActivityNotFoundException) {
                    context.startActivity(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, android.net.Uri.fromParts("package", context.packageName, null)))
                }
            },
            modifier = Modifier.padding(horizontal = 4.dp),
        ) {
            Text(str(R.string.mobile_push_open_system))
        }
    }
    for (account in section.accounts) {
        HorizontalDivider(modifier = Modifier.padding(vertical = 4.dp))
        Column(modifier = Modifier.fillMaxWidth().padding(horizontal = INSET, vertical = 8.dp).semantics(mergeDescendants = true) {}) {
            Text(account.name, style = MaterialTheme.typography.bodyLarge)
            Text(tr(account.state), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
            account.gatewayNote?.let {
                Text(tr(it), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
    }
}

@Composable
private fun Caption(text: String) {
    Text(
        text,
        style = MaterialTheme.typography.bodySmall,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        modifier = Modifier.padding(start = INSET, end = INSET, bottom = 8.dp),
    )
}

/**
 * The app's terms of use, privacy policy and support page (Google Play asks for the first two
 * inside the app), at the facade's addresses ([AppCore.legalLinks]), opened as the room's links are.
 */
@Composable
private fun LegalPages(core: AppCore) {
    val opener = rememberLinkOpener(core)
    val links = core.legalLinks
    TextButton(onClick = { opener.open(links.terms) }, modifier = Modifier.padding(horizontal = 4.dp)) {
        Text(str(R.string.legal_terms))
    }
    TextButton(onClick = { opener.open(links.privacy) }, modifier = Modifier.padding(horizontal = 4.dp)) {
        Text(str(R.string.legal_privacy))
    }
    TextButton(onClick = { opener.open(links.support) }, modifier = Modifier.padding(horizontal = 4.dp)) {
        Text(str(R.string.legal_support))
    }
}

/**
 * The rule for marking rooms read (`mark_read_on_open`, shared with every account and the
 * desktop, which the caption says): when a room is on screen ([onOpen] true), or once its
 * first unread message was.
 */
@Composable
private fun ReadRule(onOpen: Boolean, onChange: (Boolean) -> Unit) {
    ChoiceHeading(str(R.string.mobile_settings_read_rule), INSET)
    Text(
        str(R.string.mobile_settings_read_rule_scope),
        style = MaterialTheme.typography.bodySmall,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        modifier = Modifier.padding(start = INSET, end = INSET, bottom = 8.dp),
    )
    Column(Modifier.selectableGroup()) {
        RadioLine(str(R.string.mobile_settings_read_rule_on_seen), !onOpen, INSET) { onChange(false) }
        RadioLine(str(R.string.mobile_settings_read_rule_on_open), onOpen, INSET) { onChange(true) }
    }
}
