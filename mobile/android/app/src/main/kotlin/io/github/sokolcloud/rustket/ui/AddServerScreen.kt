package io.github.sokolcloud.rustket.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.app.AddServerPhase
import io.github.sokolcloud.rustket.app.AddServerRequest
import io.github.sokolcloud.rustket.app.AddServerViewModel
import io.github.sokolcloud.rustket.app.AppCore
import io.github.sokolcloud.rustket.app.SpokenRules
import io.github.sokolcloud.rustket.app.SubmitRules

@Composable
fun AddServerScreen(
    core: AppCore,
    request: AddServerRequest,
    cancellable: Boolean,
    onCancel: () -> Unit,
    padding: PaddingValues,
) {
    val model: AddServerViewModel = viewModel()
    LaunchedEffect(request.id) { model.apply(request) }
    val address by model.address.collectAsStateWithLifecycle()
    val phase by model.phase.collectAsStateWithLifecycle()
    // Leaving clears the address and the candidate (an address may carry a password).
    val leave = {
        model.clear()
        onCancel()
    }
    // Back steps from the probe or the candidate to the address before it leaves the screen.
    BackHandler(enabled = cancellable || phase !is AddServerPhase.Edit) {
        if (!model.back() && cancellable) leave()
    }

    ScreenColumn(padding) {
        // The top bar carries the title.
        if (phase !is AddServerPhase.Found) Text(str(R.string.add_server_subtitle), style = MaterialTheme.typography.bodyMedium)
        request.linkNotice()?.let { Text(tr(it), style = MaterialTheme.typography.bodyLarge) }
        when (val p = phase) {
            is AddServerPhase.Edit, AddServerPhase.Probing -> {
                val editing = p is AddServerPhase.Edit
                val error = (p as? AddServerPhase.Edit)?.error?.let { tr(it) }
                val probing = str(R.string.mobile_add_server_probing)
                val say = rememberSay()
                OutlinedTextField(
                    value = address,
                    onValueChange = { if (editing) model.setAddress(it) },
                    modifier = Modifier.fillMaxWidth().wholeInView().fieldError(error, answer = true),
                    enabled = fieldEnabled(!editing),
                    readOnly = fieldReadOnly(!editing),
                    singleLine = true,
                    label = { Text(str(R.string.add_server_url_label)) },
                    placeholder = { Text(str(R.string.add_server_url_placeholder)) },
                    supportingText = { Text(str(R.string.add_server_url_help)) },
                    isError = error != null,
                    keyboardOptions = KeyboardOptions(
                        capitalization = KeyboardCapitalization.None,
                        autoCorrectEnabled = false,
                        keyboardType = KeyboardType.Uri,
                        imeAction = ImeAction.Go,
                    ),
                    keyboardActions = KeyboardActions(
                        onGo = {
                            // The button is not the one with the focus: its busy state would not be read.
                            if (SubmitRules.takesTap(!editing, address.isNotBlank())) say(probing)
                            model.probe()
                        },
                    ),
                )
                error?.let { ErrorLine(it, live = false, modifier = Modifier.readerAnswer(p, it)) }
                FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    SubmitButton(str(R.string.add_server_connect), probing, busy = !editing, enabled = address.isNotBlank(), onClick = model::probe)
                    if (cancellable || !editing) {
                        // While the server is checked: back to the address.
                        TextButton(onClick = { if (editing) leave() else model.back() }) { Text(str(R.string.add_server_cancel)) }
                    }
                }
            }
            is AddServerPhase.Found -> {
                val info = p.info
                Card(modifier = Modifier.fillMaxWidth()) {
                    Column(modifier = Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        // The answer to "Connect", which is gone; for a server that is there already the line under the card is.
                        Text(
                            info.siteName,
                            style = MaterialTheme.typography.titleLarge,
                            modifier = Modifier.readerAnswer(info.takeIf { it.existingServerId == null }, info.siteName).semantics { heading() },
                        )
                        Text(info.url, style = MaterialTheme.typography.bodyMedium)
                        Text(
                            info.version?.let { str(R.string.mobile_add_server_version, it) }
                                ?: str(R.string.mobile_add_server_version_unknown),
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                }
                val existing = info.existingServerId
                if (existing != null) {
                    val duplicate = str(R.string.add_server_duplicate)
                    val spoken = SpokenRules.about(info.siteName, duplicate)
                    ErrorLine(duplicate, spoken = spoken, live = false, modifier = Modifier.readerAnswer(info, spoken))
                    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        Button(onClick = {
                            model.clear()
                            core.select(existing)
                        }) {
                            Text(str(R.string.mobile_add_server_open_existing))
                        }
                        TextButton(onClick = { model.back() }) { Text(str(R.string.login_back)) }
                    }
                } else {
                    val add = str(R.string.deeplink_add_server_confirm)
                    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        SubmitButton(add, str(R.string.mobile_settings_saving), busy = p.adding, enabled = true, onClick = model::add)
                        if (!p.adding) TextButton(onClick = { model.back() }) { Text(str(R.string.login_back)) }
                    }
                }
            }
        }
    }
}
