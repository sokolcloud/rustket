package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.LostUnsent
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** What is unsent over the end of the process and of a session. */
class UnsentTest {
    @Test
    fun theCoreIsToldToKeepWhatIsUnsentBeforeItStarts() {
        val name = "src/main/kotlin/io/github/sokolcloud/rustket/RustketApp.kt"
        val file = listOf(java.io.File(name), java.io.File("app/$name")).firstOrNull { it.isFile } ?: error("$name not found")
        val code = SourceGuard.stripComments(file.readText())
        val keep = code.indexOf("rustket.setKeepUnsent(KeepUnsent(messages = true, drafts = true, uploads = true, whileSuspended = true))")
        assertTrue(keep >= 0 && keep < code.indexOf("core.launch()"))
    }

    @Test
    fun aLostSessionsLineNamesOnlyWhatWent() {
        fun messages(n: Int) = text("mobile.login.lost_messages", "count" to n)
        fun drafts(n: Int) = text("mobile.login.lost_drafts", "count" to n)
        assertNull(LoginRules.lost(null, 0))
        assertNull(LoginRules.lost(LostUnsent(0u, 0u), 0))
        val both = LoginRules.lost(LostUnsent(2u, 1u), 0)
        assertEquals(text("mobile.login.lost_both", "messages" to messages(2), "drafts" to drafts(1)), both)
        assertEquals(text("mobile.login.lost", "what" to messages(5)), LoginRules.lost(LostUnsent(5u, 0u), 0))
        assertEquals(text("mobile.login.lost", "what" to drafts(3)), LoginRules.lost(LostUnsent(0u, 3u), 0))
        // Still in this process: they come back with the sign-in.
        assertEquals(text("mobile.login.lost", "what" to drafts(1)), LoginRules.lost(LostUnsent(0u, 3u), 2))
        assertNull(LoginRules.lost(LostUnsent(0u, 1u), 2))
        for (l in listOf(LostUnsent(1u, 1u), LostUnsent(1u, 0u), LostUnsent(0u, 1u))) assertResolvable(LoginRules.lost(l, 0)!!)
    }
}
