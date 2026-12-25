package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.CredentialFactor
import io.github.sokolcloud.rustket.ffi.Encryption
import io.github.sokolcloud.rustket.ffi.EncryptionFailure
import io.github.sokolcloud.rustket.ffi.PassphraseRules
import io.github.sokolcloud.rustket.ffi.SignedOutReason
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * The own keys' reset around the credentials' sheet: offered per state, the warning in the
 * desktop's words and only it opens the second factor's turn (never one tap, never a restored
 * state), the login screen's line after it whatever reason the server gave, and the wiring.
 */
class KeyResetTest {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)

    @After
    fun stop() = scope.cancel()

    private val calls = object : KeyCalls {
        override fun rules(candidate: String) = PassphraseRules(emptyList(), false)

        override suspend fun change(passphrase: String) = error("not here")

        override suspend fun reset(factor: CredentialFactor, proof: String?) = error("never from this model")
    }

    private fun model() = KeysModel(calls, scope, post = {}, log = {})

    private val states = listOf(
        Encryption.Off,
        Encryption.Loading,
        Encryption.PassphraseNeeded(false),
        Encryption.PassphraseToSave,
        Encryption.Ready,
        Encryption.ReadOnly,
        Encryption.Failed(EncryptionFailure.KEYS_UNUSABLE, false),
    )

    @Test
    fun theResetIsOfferedInEveryStateTheFacadeTakesIt() {
        for (e in states) {
            for (signedIn in listOf(false, true)) {
                val expected = signedIn && e != Encryption.Off && e != Encryption.ReadOnly && e != Encryption.Loading
                assertEquals("$e $signedIn", expected, KeyRules.section(e, signedIn).reset)
            }
        }
    }

    @Test
    fun theWarningNamesEverythingInTheDesktopsWords() {
        val lines = KeyRules.resetWarning()
        assertEquals(listOf(text("e2e.account_reset_help"), text("e2e.account_reset_confirm")), lines)
        for (l in lines) assertResolvable(l)
        for (k in listOf("e2e.account_reset_title", "e2e.account_reset", "e2e.forgot_password", "e2e.cancel")) assertResolvable(text(k))
    }

    @Test
    fun theLoginScreenSaysTheResetWhateverTheServerSaid() {
        val done = text("mobile.e2e.reset_done", "done" to text("e2e.account_reset_done"), "then" to text("e2e.account_reset_done_body"))
        assertResolvable(done)
        for (reason in listOf(null) + SignedOutReason.entries) {
            assertEquals("$reason", done, KeyRules.signedOutLine(reason, keysReset = true))
            assertEquals("$reason", StatusText.signedOut(reason), KeyRules.signedOutLine(reason, keysReset = false))
        }
    }

    @Test
    fun onlyTheConfirmedWarningOpensTheTurn() {
        val m = model()
        // Nothing asked: no confirmation, no turn (one tap, a restored state).
        assertFalse(m.confirmReset())
        m.stateChanged(Encryption.Off, signedIn = true)
        assertFalse(m.askReset())
        assertFalse(m.resetAsk.value)
        m.stateChanged(Encryption.PassphraseNeeded(false), signedIn = true)
        assertTrue(m.askReset())
        assertTrue(m.resetAsk.value)
        // Cancel: gone, and a confirmation afterwards does nothing.
        m.cancelReset()
        assertFalse(m.confirmReset())
        // Through `Loading` the warning stays, but its confirmation waits for the state.
        assertTrue(m.askReset())
        m.stateChanged(Encryption.Loading, signedIn = true)
        assertTrue(m.resetAsk.value)
        assertFalse(m.confirmReset())
        // Not answered by a vanished warning: it stays until the state settles.
        assertTrue(m.resetAsk.value)
        m.stateChanged(Encryption.Ready, signedIn = true)
        assertTrue(m.resetAsk.value)
        assertTrue(m.confirmReset())
        assertFalse(m.resetAsk.value)
        assertTrue(m.askReset())
        assertTrue(m.confirmReset())
        assertFalse("once", m.confirmReset())
        // A state without the reset, a sign-out, the screen left, the account gone: the warning goes.
        assertTrue(m.askReset())
        m.stateChanged(Encryption.ReadOnly, signedIn = true)
        assertFalse(m.resetAsk.value)
        m.stateChanged(Encryption.Ready, signedIn = true)
        assertTrue(m.askReset())
        m.stateChanged(Encryption.Ready, signedIn = false)
        assertFalse(m.resetAsk.value)
        m.stateChanged(Encryption.Ready, signedIn = true)
        assertTrue(m.askReset())
        m.cancelResetUnless { true }
        assertTrue(m.resetAsk.value)
        m.cancelResetUnless { false }
        assertFalse(m.resetAsk.value)
        assertTrue(m.askReset())
        m.closeScreens()
        assertFalse(m.resetAsk.value)
    }

    private fun source(path: String): String {
        val p = "src/main/kotlin/io/github/sokolcloud/rustket/$path"
        val file = listOf(java.io.File(p), java.io.File("app/$p")).firstOrNull { it.isFile } ?: error("$p not found")
        return SourceGuard.stripComments(file.readText())
    }

    /**
     * The sites in `src/main` that open a [CredentialModel]'s turn: `credentials.open(`, any
     * `.open(CredentialKind…`, and, in the files that hold the model, any `.open(` with an argument
     * (but on a receiver known to be something else) or a call of `open(` with one inside the
     * model's own file. Each as "file:function".
     */
    private fun credentialOpenSites(): List<String> {
        val root = listOf(java.io.File("src/main/kotlin"), java.io.File("app/src/main/kotlin")).first { it.isDirectory }
        val anywhere = Regex("""credentials\??\.open\(|\.open\(\s*CredentialKind\b""")
        val holders = Regex("""(\w+)\??\.open\(\s*[\w(]""")
        // Receivers that are known not to be a credential model (a new one is reviewed here).
        val others = setOf("showSteps", "encryption", "report", "deletion")
        val own = Regex("""(?<![.\w])open\(\s*[\w(]""")
        val sites = mutableListOf<String>()
        for (f in root.walkTopDown().filter { it.isFile && it.name.endsWith(".kt") }) {
            val code = SourceGuard.stripComments(f.readText())
            val holdsModel = code.contains("CredentialModel") || code.contains(".credentials")
            val found = sortedSetOf<Int>()
            anywhere.findAll(code).forEach { found += it.range.first }
            if (holdsModel) holders.findAll(code).filter { it.groupValues[1] !in others }.forEach { found += it.range.first }
            if (f.name == "Credentials.kt") own.findAll(code).forEach { found += it.range.first }
            for (at in found) {
                // Leave out the declaration `fun open(kind: …)`.
                if (code.lastIndexOf("fun ", at).let { it >= 0 && code.substring(it, at).matches(Regex("""fun\s+$""")) }) continue
                val fn = Regex("""fun\s+(?:<[^>]*>\s*)?(?:\w+\.)?(\w+)\s*\(""").findAll(code.substring(0, at)).lastOrNull()?.groupValues?.get(1)
                sites += "${f.name}:$fn"
            }
        }
        return sites.sorted()
    }

    private fun function(code: String, start: String): String {
        val at = code.indexOf(start)
        assertTrue("$start not found", at >= 0)
        return code.substring(at, code.indexOf("\n}\n", at))
    }

    /**
     * The warnings of the encryption screens scroll where they do not fit (landscape at a large
     * font cut the reset's warning short with "Confirm" on screen): the reset's, a room's
     * encryption actions and key reset (`ConfirmAction`), "I saved it" and the sign-out's; also the
     * "Sign in as …?" confirmation, the link's warning and "Remove server" (`ui/Dialogs.kt`).
     */
    @Test
    fun theWarningsScrollInsideTheirDialogs() {
        val dialogs = source("ui/Dialogs.kt")
        val shared = function(dialogs, "fun DialogText(")
        assertTrue(shared.contains("val scroll = rememberScrollState()"))
        // By touch and with the keys, the same scroll.
        assertTrue(shared.contains("Column(\n        Modifier.keyScroll(scroll) { scroll.viewportSize }.verticalScroll(scroll),"))
        val warning = function(source("ui/ProfileScreen.kt"), "private fun KeyResetWarning(")
        assertTrue(warning.contains("text = {\n            DialogText {\n                for (line in KeyRules.resetWarning()) Text(tr(line))"))
        val confirm = function(source("ui/RoomDetails.kt"), "private fun ConfirmAction(")
        assertTrue(confirm.contains("text = {\n            DialogText(spacing = 0.dp) {\n                Text(tr(question))"))
        val enc = source("ui/Encryption.kt")
        assertTrue(enc.contains("text = { DialogText { Text(tr(EncryptionRules.savedConfirmBody())"))
        val leave = function(enc, "fun LeaveDialog(")
        assertTrue(leave.contains("text = {\n                    DialogText {\n"))
        // The "Sign in as …?" confirmation and the link's warning scroll the same way.
        val signIn = function(dialogs, "fun ConfirmDialog(")
        assertTrue(signIn.contains("text = {\n            DialogText {\n                Text(str(R.string.deeplink_confirm_question)"))
        assertTrue(signIn.contains("str(R.string.mobile_confirm_warning)"))
        // An account without a user name does not pass for one with only a display name.
        assertTrue(signIn.contains("                Text(str(R.string.mobile_confirm_username, confirmation.username ?: \"—\"))"))
        val link = function(dialogs, "fun WarningDialog(")
        assertTrue(link.contains("text = { DialogText { Text(tr(warning.body)) } },"))
        val remove = function(dialogs, "fun RemoveServerDialog(")
        assertTrue(remove.contains("text = {\n            DialogText {\n                Text(str(R.string.app_remove_body, label))\n                if (unsent) Text(str(R.string.mobile_leave_unsent))"))
        // No other text slot of these dialogs holds a paragraph outside it.
        for (code in listOf(warning, confirm, leave, signIn, link, remove)) assertFalse(Regex("""text = \{\s*(Column|Text)\(""").containsMatchIn(code))
    }

    /** No JVM test draws these screens: a guard that every way in goes through the warning. */
    @Test
    fun everyWayInGoesThroughTheWarning() {
        val enc = source("ui/Encryption.kt")
        val rows = function(enc, "fun KeySectionRows(")
        assertTrue(rows.contains("if (section.reset) {"))
        assertTrue(rows.contains("core.askKeyReset(entry.serverId)"))
        val host = function(enc, "fun EncryptionHost(")
        assertTrue(host.contains("val forgot = timed?.snapshot?.let { s -> KeyRules.section(s.encryption, KeyRules.signedIn(s.phase)).reset } == true"))
        assertTrue(host.contains("onForgot = if (forgot) ({ core.askKeyReset(entry.serverId) }) else null"))
        // The hint after a wrong passphrase names no other app where the sheet offers the reset.
        assertTrue(function(enc, "private fun UnlockSheet(").contains("EncryptionRules.lostHint(s, resetOffered = onForgot != null)"))
        val profile = source("ui/ProfileScreen.kt")
        assertTrue(profile.contains("if (askingReset) KeyResetWarning(core, entry)"))
        val warning = function(profile, "private fun KeyResetWarning(")
        assertTrue(warning.contains("for (line in KeyRules.resetWarning()) Text(tr(line))"))
        assertTrue(warning.contains("onClick = { core.confirmKeyReset(entry.serverId) }, enabled = offered"))
        assertFalse(warning.contains("rememberSaveable"))
        val core = source("app/AppCore.kt")
        val ask = function(core.replace("\n    }\n", "\n}\n"), "fun askKeyReset(")
        assertTrue(ask.contains(".reset) return"))
        assertTrue(ask.contains("entry.keys.askReset()"))
        // Every call in the app that opens a credential turn, by the function it is in: exactly the
        // two known ones (a new path with a computed kind fails here).
        assertEquals(listOf("AppCore.kt:confirmKeyReset", "AppCore.kt:openCredentials"), credentialOpenSites())
        assertEquals(1, Regex("""credentials\.open\(CredentialKind\.ENCRYPTION_RESET\)""").findAll(core).count())
        assertTrue(core.contains("if (entry.keys.confirmReset() && ProfileRules.onScreen(navFlow.value, serverId)) entry.credentials.open(CredentialKind.ENCRYPTION_RESET)"))
        // The general way into the credentials' turns refuses the reset's: only the warning opens it.
        val open = function(core.replace("\n    }\n", "\n}\n"), "fun openCredentials(")
        assertTrue(open.contains("if (kind == CredentialKind.ENCRYPTION_RESET) return"))
        assertTrue(open.indexOf("if (kind == CredentialKind.ENCRYPTION_RESET) return") < open.indexOf("entry.credentials.open(kind)"))
        assertTrue(core.contains("if (!ProfileRules.onScreen(nav, e.serverId)) e.keys.cancelResetUnless { ProfileRules.onScreen(navFlow.value, e.serverId) }"))
        assertTrue(core.contains("keysReset = { if (account.state().phase is AccountPhase.SignedOut) entry.keysResetFlow.value = true },"))
        // No screen opens it by itself: only the credentials' sheet names it, to draw it.
        val dir = listOf(java.io.File("src/main/kotlin/io/github/sokolcloud/rustket/ui"), java.io.File("app/src/main/kotlin/io/github/sokolcloud/rustket/ui")).first { it.isDirectory }
        for (f in dir.listFiles()!!.filter { it.name != "CredentialSheet.kt" }) {
            assertFalse(f.name, SourceGuard.stripComments(f.readText()).contains("ENCRYPTION_RESET"))
        }
        assertFalse(source("ui/CredentialSheet.kt").contains("openCredentials("))
        val login = source("ui/LoginScreen.kt")
        assertTrue(login.contains("DeleteRules.signedOutLine(deleted, deleting, unsure, phase.reason, keysReset)?.let { key(it) { Notice(tr(it)) } }"))
        assertTrue(login.contains("if (!deleted) LoginRules.lost(login.lost, core.draftsHeld(id))?.let { key(it) { Notice(tr(it)) } }"))
    }
}
