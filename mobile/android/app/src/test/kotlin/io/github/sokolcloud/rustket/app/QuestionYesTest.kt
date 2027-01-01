package io.github.sokolcloud.rustket.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * The yes of a question rests until the question could be read ([QuestionRules]), and every dialog
 * that asks has that button (`QuestionYes`): no JVM test draws them (`LeaveDialogTest` taps them on a device).
 */
class QuestionYesTest {
    private val sources: Map<String, String> by lazy {
        val p = "src/main/kotlin/io/github/sokolcloud/rustket"
        val dir = listOf(java.io.File(p), java.io.File("app/$p")).first { it.isDirectory }
        dir.walk().filter { it.extension == "kt" }.associate { it.relativeTo(dir).invariantSeparatorsPath to SourceGuard.stripComments(it.readText()) }
    }

    @Test
    fun aTapCountsOnceTheQuestionWasThereLongEnough() {
        assertFalse(QuestionRules.counts(0))
        assertFalse(QuestionRules.counts(ButtonRules.REST_MS - 1))
        assertTrue(QuestionRules.counts(ButtonRules.REST_MS))
        assertTrue(QuestionRules.counts(60_000))
    }

    /** The dialogs of [code], each whole. */
    private fun dialogs(code: String): List<String> = Regex("""\b(Basic|DatePicker|TimePicker)?(Alert)?Dialog\(""").findAll(code)
        .filter { it.value != "Dialog(" && !code.substring(0, it.range.first).endsWith("fun ") }
        .map { m -> code.substring(m.range.first, closing(code, m.range.last, '(', ')') + 1) }
        .toList()

    private fun closing(code: String, from: Int, open: Char, close: Char): Int {
        var depth = 0
        for (i in from until code.length) {
            if (code[i] == open) depth++
            if (code[i] == close && --depth == 0) return i
        }
        error("not closed")
    }

    /** What is given as the yes of [dialog]. */
    private fun yes(dialog: String): String {
        val at = dialog.indexOf("confirmButton = ")
        assertTrue(dialog, at >= 0)
        val value = at + "confirmButton = ".length
        val end = if (dialog[value] == '{') closing(dialog, value, '{', '}') + 1 else dialog.indexOf(',', value)
        return dialog.substring(value, end).replace(Regex("""\s+"""), " ")
    }

    /** The dialogs whose button asks for nothing that could not be taken back: the file, how the button begins. */
    private val others = listOf(
        // "Sign in as …?": it has a longer rest of its own, which each touch begins anew ([ConfirmGate]).
        "ui/Dialogs.kt" to "{ TextButton(onClick = { answer(true) }, enabled = enabled)",
        // It only tells something, and closes.
        "ui/Dialogs.kt" to "{ TextButton(onClick = onDismiss)",
        // While the account is looked at: only "Cancel".
        "ui/Encryption.kt" to "{}",
        // "Save to phone": the system asks next where to.
        "ui/Files.kt" to "{ TextButton(onClick = { noApp = null val file =",
        // A day, and a time in both pickers: put into the sheet, which has its own "Save".
        "ui/StatusSheet.kt" to "{ TextButton( onClick = { dates.selectedDateMillis?.let",
        "ui/StatusSheet.kt" to "set",
        "ui/StatusSheet.kt" to "set",
    )

    @Test
    fun everyQuestionsYesRests() {
        val left = others.toMutableList()
        var questions = 0
        for ((file, code) in sources) for (dialog in dialogs(code)) {
            val yes = yes(dialog)
            if (yes.startsWith("{ QuestionYes(")) {
                questions++
                continue
            }
            val known = left.firstOrNull { (where, start) -> where == file && if (start.length > 3) yes.startsWith(start) else yes == start }
            assertTrue("$file: a question's yes is a QuestionYes, or the dialog is listed here with its reason: $yes", left.remove(known))
        }
        assertEquals("no longer there", emptyList<Pair<String, String>>(), left)
        assertEquals(12, questions)
    }

    @Test
    fun theYesIsDrawnAsAnyOther() {
        val code = sources.getValue("ui/Dialogs.kt")
        val button = code.substring(code.indexOf("fun QuestionYes(")).substringBefore("\n}\n")
        // Anew for another question in the same place; asked at the tap, never greyed.
        assertTrue(button.contains("val since = remember(question) { clock() }"))
        assertTrue(button.contains("TextButton(onClick = { if (QuestionRules.counts(clock() - since)) onClick() }, enabled = enabled, content = content)"))
    }
}
