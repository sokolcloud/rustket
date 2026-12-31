package io.github.sokolcloud.rustket.app

import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * The sheets for a password, an address, a passphrase and the account's deletion: over what was typed there a
 * gesture does not close them, Back and a button do.
 */
class SecretSheetsTest {
    @Test
    fun aGestureClosesOnlyWhatHoldsNothing() {
        assertTrue(SheetRules.closesByGesture(sending = false, listOf("", "")))
        assertFalse(SheetRules.closesByGesture(sending = false, listOf("", "x")))
        assertFalse("a password may be of spaces", SheetRules.closesByGesture(sending = false, listOf(" ")))
        assertTrue("what is sent goes on without the sheet", SheetRules.closesByGesture(sending = true, listOf("x")))
    }

    @Test
    fun everyFieldOfASheetCounts() {
        for (kind in CredentialKind.entries) {
            val empty = CredentialState(kind = kind)
            assertTrue(CredentialRules.closesByGesture(empty))
            for (field in CredentialField.entries) {
                val typed = empty.copy(form = CredentialForm().with(field, "x"))
                assertFalse("$field", CredentialRules.closesByGesture(typed))
                assertTrue("$field", CredentialRules.closesByGesture(typed.copy(sending = true)))
            }
        }
        val deletion = DeletionState(open = true)
        assertTrue(DeleteRules.closesByGesture(deletion))
        assertFalse(DeleteRules.closesByGesture(deletion.copy(secret = "x")))
        assertTrue(DeleteRules.closesByGesture(deletion.copy(secret = "x", sending = true)))
        val change = ChangeState(open = true)
        assertTrue(KeyRules.closesByGesture(change))
        assertFalse(KeyRules.closesByGesture(change.copy(typed = Secret.of("x"))))
        assertFalse(KeyRules.closesByGesture(change.copy(confirm = Secret.of("x"))))
        assertTrue(KeyRules.closesByGesture(change.copy(typed = Secret.of("x"), busy = true)))
        val unlock = UnlockState(open = true)
        assertTrue(EncryptionRules.closesByGesture(unlock))
        assertFalse(EncryptionRules.closesByGesture(unlock.copy(typed = Secret.of("x"))))
        assertTrue(EncryptionRules.closesByGesture(unlock.copy(typed = Secret.of("x"), busy = true)))
    }

    /** Asked at the drag, at the closing and for Back, and each sheet has a button that closes it. */
    @Test
    fun theSheetsAskTheRule() {
        val sheets = listOf(
            Triple("CredentialSheet.kt", "CredentialRules", "model.state"),
            Triple("DeleteAccountSheet.kt", "DeleteRules", "model.state"),
            Triple("Encryption.kt", "KeyRules", "model.change"),
            Triple("Encryption.kt", "EncryptionRules", "model.unlock"),
        )
        for ((file, rules, state) in sheets) {
            val code = source("ui/$file")
            assertTrue(rules, code.contains("confirmValueChange = { it != SheetValue.Hidden || $rules.closesByGesture($state.value) },"))
            assertTrue(rules, code.contains("onDismissRequest = { if ($rules.closesByGesture($state.value)) "))
            assertTrue(rules, code.contains("SheetStays(sheet, !$rules.closesByGesture(s), onBack = "))
        }
        // No other sheet of these files closes over a text.
        for ((file, count) in listOf("CredentialSheet.kt" to 1, "DeleteAccountSheet.kt" to 1, "Encryption.kt" to 2)) {
            assertEquals(file, count, Regex("""\bAppSheet\(""").findAll(source("ui/$file")).count())
        }
        // The change of a password or an address had no button to leave it.
        assertTrue(source("ui/CredentialSheet.kt").contains("TextButton(onClick = close, modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp)) { Text(str(R.string.app_cancel)) }"))
    }

    private fun source(path: String): String {
        val file = listOf("src/main", "app/src/main").map { File("$it/kotlin/io/github/sokolcloud/rustket/$path") }.first(File::isFile)
        return file.readText()
    }
}
