package io.github.sokolcloud.rustket.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.SheetValue
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.app.AccountEntry
import io.github.sokolcloud.rustket.app.ReportModel
import io.github.sokolcloud.rustket.app.ReportRules
import io.github.sokolcloud.rustket.app.ReportSaid
import io.github.sokolcloud.rustket.app.ReportState
import io.github.sokolcloud.rustket.app.SubmitRules
import io.github.sokolcloud.rustket.app.text

/**
 * The report sheet of [entry] ([ReportModel]), over the screen it was opened from: the desktop's
 * title and explanation, the description's field (limited to the facade's bound, with the
 * characters left when few are), "Report" and Cancel. While its report is being sent it says so,
 * takes no tap and does not close (a change of the navigation still closes it; the report goes
 * on). Over a typed text only "Cancel" and Back close it ([ReportRules.closesByGesture]). How a
 * send ended is said in the sheet and announced. The text lives in the model only: no saved state.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ReportSheetHost(entry: AccountEntry) {
    val model = entry.report
    val state by model.state.collectAsStateWithLifecycle()
    val target = state.target ?: return
    // Refused, Material puts a dragged sheet back in its place and does nothing for a tap outside. The dismiss
    // action of the sheet's handle asks the same and cannot be told from that tap: over a typed text a screen
    // reader closes the sheet with "Cancel" or Back.
    val sheet = rememberSheetState(
        skipPartiallyExpanded = true,
        confirmValueChange = { it != SheetValue.Hidden || ReportRules.closesByGesture(model.state.value) },
    )
    // Asked again: a sheet dragged down as it opens (a turned phone) counts as hidden without a refusal.
    val gesture = { if (ReportRules.closesByGesture(model.state.value)) model.dismiss() }
    AppSheet(onDismissRequest = gesture, modifier = Modifier.sheetTitle(tr(ReportRules.title(target))), sheetState = sheet) {
        SheetStays(state.busy)
        val stays by rememberUpdatedState(!ReportRules.closesByGesture(state))
        LaunchedEffect(sheet) { sheet.keepShown { stays } }
        // Material's Back asks to hide the sheet, which is refused over a typed text.
        BackHandler(enabled = !state.busy && !ReportRules.closesByGesture(state), onBack = model::dismiss)
        Column(
            Modifier
                .fillMaxWidth()
                .imePadding()
                .verticalScroll(rememberScrollState())
                .sheetSides()
                .padding(horizontal = 16.dp)
                .padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(tr(ReportRules.title(target)), style = MaterialTheme.typography.titleMedium, modifier = Modifier.semantics { heading() })
            Text(tr(ReportRules.body(target)), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
            // Keyed by the sheet's opening: another report starts with an empty field.
            androidx.compose.runtime.key(state.seq) { ReportField(model, state) }
            if (state.busy) Progress(tr(text("mobile.report.sending")), live = true)
            state.said?.let { ReportSaidLine(it) }
            // Under each other where a large font leaves no room for both.
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End), modifier = Modifier.fillMaxWidth()) {
                TextButton(onClick = model::dismiss, enabled = !state.busy, modifier = Modifier.heightIn(min = 48.dp)) {
                    Text(str(R.string.room_timeline_cancel))
                }
                // Enabled while the report is sent, so that it keeps the focus; the line above says what runs.
                Button(
                    onClick = { if (SubmitRules.takesTap(state.busy, model.canSend(state))) model.send() },
                    enabled = SubmitRules.enabled(state.busy, model.canSend(state)),
                    modifier = Modifier.heightIn(min = 48.dp),
                ) {
                    Text(str(R.string.room_timeline_report_send))
                }
            }
        }
    }
}

/** The description: several lines, never more than the facade's bound; what is left said when little is. */
@Composable
private fun ReportField(model: ReportModel, state: ReportState) {
    val max = model.maxChars()
    // The field's own value (its cursor), seeded from the model, which keeps the text across a rotation.
    var field by remember { mutableStateOf(TextFieldValue(state.text, TextRange(state.text.length))) }
    // The model's own changes: the field takes the model's text as it is now.
    LaunchedEffect(state.text) {
        val now = model.state.value.text
        if (field.text != now) field = TextFieldValue(now, TextRange(now.length))
    }
    val left = ReportRules.left(field.text, max)
    val label = str(R.string.room_timeline_report_placeholder)
    OutlinedTextField(
        value = field,
        onValueChange = {
            val (fitted, cursor) = ReportRules.fitted(field.text, it.text, max)
            // A cut paste leaves the cursor after what was kept of it, not at the end of the text.
            field = if (cursor == null) it else TextFieldValue(fitted, TextRange(cursor))
            // A keystroke the model refused (the report is being sent) does not stay on screen.
            if (!model.type(fitted)) {
                val now = model.state.value.text
                field = TextFieldValue(now, TextRange(now.length))
            }
        },
        enabled = fieldEnabled(state.busy),
        readOnly = fieldReadOnly(state.busy),
        label = { Text(label) },
        minLines = 4,
        maxLines = 8,
        supportingText = left?.let { n -> { Text(tr(text("mobile.report.left", "n" to n))) } },
        // The typing place stays above the keyboard.
        modifier = Modifier.fillMaxWidth().cursorInView(field).tabLeaves(),
    )
}

/** How the last send ended: in the error colour, its words saying it; announced when it appears. */
@Composable
private fun ReportSaidLine(said: ReportSaid) {
    // The said line can sit below the keyboard (the field above it is up to eight lines).
    val requester = remember { BringIntoViewRequester() }
    LaunchedEffect(said) { requester.bringIntoView() }
    Text(
        tr(said.text),
        style = MaterialTheme.typography.bodyMedium,
        color = MaterialTheme.colorScheme.error,
        modifier = Modifier.bringIntoViewRequester(requester).semantics { liveRegion = LiveRegionMode.Polite },
    )
}
