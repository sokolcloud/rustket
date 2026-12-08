package io.github.sokolcloud.rustket.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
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
        Text(str(R.string.add_server_subtitle), style = MaterialTheme.typography.bodyMedium)
        request.linkNotice()?.let { Text(tr(it), style = MaterialTheme.typography.bodyLarge) }
        when (val p = phase) {
            is AddServerPhase.Edit, AddServerPhase.Probing -> {
                val editing = p is AddServerPhase.Edit
                val error = (p as? AddServerPhase.Edit)?.error
                OutlinedTextField(
                    value = address,
                    onValueChange = model::setAddress,
                    modifier = Modifier.fillMaxWidth(),
                    enabled = editing,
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
                    keyboardActions = KeyboardActions(onGo = { model.probe() }),
                )
                error?.let { ErrorLine(tr(it)) }
                if (editing) {
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        Button(onClick = model::probe, enabled = address.isNotBlank()) {
                            Text(str(R.string.add_server_connect))
                        }
                        if (cancellable) {
                            TextButton(onClick = leave) { Text(str(R.string.add_server_cancel)) }
                        }
                    }
                } else {
                    Progress(str(R.string.mobile_add_server_probing))
                    TextButton(onClick = { model.back() }) { Text(str(R.string.add_server_cancel)) }
                }
            }
            is AddServerPhase.Found -> {
                val info = p.info
                Card(modifier = Modifier.fillMaxWidth()) {
                    Column(modifier = Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        Text(info.siteName, style = MaterialTheme.typography.titleLarge)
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
                    ErrorLine(str(R.string.add_server_duplicate))
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        Button(onClick = {
                            model.clear()
                            core.select(existing)
                        }) {
                            Text(str(R.string.mobile_add_server_open_existing))
                        }
                        TextButton(onClick = { model.back() }) { Text(str(R.string.login_back)) }
                    }
                } else if (p.adding) {
                    Progress(str(R.string.deeplink_add_server_confirm))
                } else {
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        Button(onClick = model::add) { Text(str(R.string.deeplink_add_server_confirm)) }
                        TextButton(onClick = { model.back() }) { Text(str(R.string.login_back)) }
                    }
                }
            }
        }
    }
}
