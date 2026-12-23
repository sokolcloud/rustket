package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.RoomEncryption
import io.github.sokolcloud.rustket.ffi.RoomKeyState
import io.github.sokolcloud.rustket.ffi.SendEncryption
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * A room's encryption switch and the reset of its key on the details screen: offered by the
 * header's flags only, over every combination; the desktop's questions, buttons and results;
 * each refusal's line; the reset busy from the tap to the answer, once at a time; the screen's
 * wiring to these rules.
 */
class RoomKeyActionsTest {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)

    @After
    fun stop() = scope.cancel()

    private fun encryption(encrypted: Boolean, canToggle: Boolean, canResetKey: Boolean) = RoomEncryption(
        encrypted,
        if (encrypted) RoomKeyState.READY else RoomKeyState.OFF,
        null,
        SendEncryption.OFF,
        canToggle = canToggle,
        canResetKey = canResetKey,
    )

    @Test
    fun theActionsFollowTheHeadersFlagsOverEveryCombination() {
        assertEquals(emptyList<RoomAction>(), DetailsRules.encryptionActions(null))
        for (encrypted in listOf(false, true)) {
            for (toggle in listOf(false, true)) {
                for (reset in listOf(false, true)) {
                    val expected = buildList {
                        if (toggle) add(if (encrypted) RoomAction.DISABLE_ENCRYPTION else RoomAction.ENABLE_ENCRYPTION)
                        if (reset) add(RoomAction.RESET_ROOM_KEY)
                    }
                    val e = encryption(encrypted, toggle, reset)
                    assertEquals("$encrypted $toggle $reset", expected, DetailsRules.encryptionActions(e))
                    // The disable question offers the reset exactly where the reset is offered.
                    val hint = DetailsRules.resetHint(RoomAction.DISABLE_ENCRYPTION, e)
                    assertEquals("$encrypted $toggle $reset", if (reset) text("e2e.disable_room_reset_hint") else null, hint)
                    assertNull(DetailsRules.resetHint(RoomAction.ENABLE_ENCRYPTION, e))
                    assertNull(DetailsRules.resetHint(RoomAction.RESET_ROOM_KEY, e))
                }
            }
        }
        assertNull(DetailsRules.resetHint(RoomAction.DISABLE_ENCRYPTION, null))
        // Never on the room list's sheet: its actions come from the record alone.
        for (a in DetailsRules.actions(roomDetails(), admin = true)) assertFalse("$a", DetailsRules.encryption(a))
    }

    @Test
    fun eachActionAsksInTheDesktopsWords() {
        val words = mapOf(
            RoomAction.ENABLE_ENCRYPTION to listOf("e2e.enable_room", "e2e.enable_room_body", "e2e.enable_room_confirm", "e2e.enabled_for_room"),
            RoomAction.DISABLE_ENCRYPTION to listOf("e2e.disable_room", "e2e.disable_room_body", "e2e.disable_room_confirm", "e2e.disabled_for_room"),
            RoomAction.RESET_ROOM_KEY to listOf("e2e.reset_room_key", "e2e.reset_room_key_body", "e2e.reset_room_key_confirm", "e2e.room_key_reset"),
        )
        for ((a, keys) in words) {
            assertTrue("$a", DetailsRules.encryption(a))
            assertTrue("$a asks first", DetailsRules.confirms(a))
            assertEquals("$a", text(keys[0]), DetailsRules.label(a))
            assertEquals("$a", text(keys[0]), DetailsRules.title(a))
            assertEquals("$a", text(keys[1]), DetailsRules.question(a, "room"))
            assertEquals("$a", text(keys[2]), DetailsRules.button(a))
            assertEquals("$a", text(keys[3]), DetailsRules.done(a))
            for (k in keys) assertResolvable(text(k))
        }
        assertResolvable(text("e2e.disable_room_reset_hint"))
        assertResolvable(text("e2e.reset_not_ready"))
        assertFalse(DetailsRules.destructive(RoomAction.ENABLE_ENCRYPTION))
        assertTrue(DetailsRules.destructive(RoomAction.DISABLE_ENCRYPTION))
        assertTrue(DetailsRules.destructive(RoomAction.RESET_ROOM_KEY))
        // The other actions' questions have no title.
        for (a in RoomAction.entries.filter { !DetailsRules.encryption(it) }) assertNull("$a", DetailsRules.title(a))
    }

    @Test
    fun eachRefusalHasItsLine() {
        val reset = RoomAction.RESET_ROOM_KEY
        assertEquals(text("e2e.reset_not_ready"), DetailsRules.failure(FfiException.Refused(Refusal.ENCRYPTION_NOT_WAITING), reset))
        assertEquals(text("e2e.reset_no_key"), DetailsRules.failure(FfiException.Refused(Refusal.ENCRYPTION_ROOM_NO_KEY), reset))
        assertEquals(text("admin.not_allowed"), DetailsRules.failure(FfiException.Refused(Refusal.NOT_ALLOWED), reset))
        for (toggle in listOf(RoomAction.ENABLE_ENCRYPTION, RoomAction.DISABLE_ENCRYPTION)) {
            assertEquals(text("admin.not_allowed"), DetailsRules.failure(FfiException.Refused(Refusal.NOT_ALLOWED), toggle))
            assertEquals(text("e2e.err_not_ready"), DetailsRules.failure(FfiException.Refused(Refusal.ENCRYPTION_NOT_WAITING), toggle))
        }
        for (a in listOf(RoomAction.ENABLE_ENCRYPTION, RoomAction.DISABLE_ENCRYPTION, reset)) {
            assertEquals(text("mobile.admin.not_connected"), DetailsRules.failure(FfiException.NotConnected(), a))
            assertEquals(text("mobile.details.unknown_outcome"), DetailsRules.failure(FfiException.Network("x"), a))
            assertEquals(text("mobile.details.unknown_outcome"), DetailsRules.failure(FfiException.Server("x"), a))
        }
    }

    @Test
    fun theResetIsBusyFromTheTapToTheAnswerAndRunsOnce() = runBlocking<Unit> {
        val posted = CopyOnWriteArrayList<LocalizedText>()
        val acted = CopyOnWriteArrayList<RoomAction>()
        val reads = AtomicInteger()
        val answer = CompletableDeferred<Unit>()
        val digests = MutableSharedFlow<ULong?>(replay = 1).apply { tryEmit(null) }
        val m = RoomDetailsModel(
            OpenRoom("s", "R"),
            CoroutineScope(scope.coroutineContext + SupervisorJob(scope.coroutineContext[Job])),
            digests,
            read = {
                reads.incrementAndGet()
                roomDetails(kind = io.github.sokolcloud.rustket.ffi.RoomKind.Private)
            },
            act = { a ->
                acted += a
                if (a == RoomAction.RESET_ROOM_KEY) answer.await() else throw FfiException.Refused(Refusal.NOT_ALLOWED)
            },
            post = { posted += it },
            done = {},
            log = {},
            actionScope = scope,
        )
        m.state.await("read") { it.details != null }
        val before = reads.get()
        m.run(RoomAction.RESET_ROOM_KEY)
        m.state.await("busy") { it.busy == RoomAction.RESET_ROOM_KEY }
        // A second tap, or the switch, while it runs: nothing.
        m.run(RoomAction.RESET_ROOM_KEY)
        m.run(RoomAction.DISABLE_ENCRYPTION)
        // Busy comes before the call is made.
        io.github.sokolcloud.rustket.waitUntil("asked") { acted.isNotEmpty() }
        assertEquals(listOf(RoomAction.RESET_ROOM_KEY), acted.toList())
        assertTrue(posted.isEmpty())
        answer.complete(Unit)
        m.state.await("idle") { it.busy == null }
        io.github.sokolcloud.rustket.waitUntil("the result") { posted.toList() == listOf(text("e2e.room_key_reset")) }
        io.github.sokolcloud.rustket.waitUntil("read again") { reads.get() > before }
        // A refusal is said as its line, nothing as done.
        m.run(RoomAction.DISABLE_ENCRYPTION)
        io.github.sokolcloud.rustket.waitUntil("the refusal") { posted.size == 2 }
        assertEquals(text("admin.not_allowed"), posted[1])
        assertEquals(listOf(RoomAction.RESET_ROOM_KEY, RoomAction.DISABLE_ENCRYPTION), acted.toList())
        m.close()
    }

    private fun source(path: String): String {
        val p = "src/main/kotlin/io/github/sokolcloud/rustket/$path"
        val file = listOf(java.io.File(p), java.io.File("app/$p")).firstOrNull { it.isFile } ?: error("$p not found")
        return SourceGuard.stripComments(file.readText())
    }

    /** No JVM test draws the details screen: a guard that it offers what the rules say and asks first. */
    @Test
    fun theDetailsScreenOffersWhatTheHeaderSaysAndAsksFirst() {
        val ui = source("ui/RoomDetails.kt")
        val at = ui.indexOf("private fun DetailsScreen(")
        val screen = ui.substring(at, ui.indexOf("\n}\n", at))
        assertTrue(screen.contains("val encryption = DetailsRules.encryptionActions(header?.encryption)"))
        // One list for the rows, the question and the keyboard's next place.
        assertTrue(screen.contains("val actions = if (d == null) emptyList() else DetailsRules.actions(d, admin = true) + encryption"))
        assertTrue(screen.contains("if (DetailsRules.confirms(a)) asking = a else model.run(a)"))
        assertTrue(screen.contains("asking?.takeIf { it in actions }"))
        assertTrue(screen.contains("hint = DetailsRules.resetHint(a, header?.encryption),"))
        // The sheet of the room list offers none of them.
        val sheet = ui.substring(ui.indexOf("fun RoomSheetHost("))
        assertFalse(sheet.contains("encryptionActions"))
        val core = source("app/AppCore.kt")
        assertTrue(core.contains("RoomAction.ENABLE_ENCRYPTION -> h.setEncrypted(true)"))
        assertTrue(core.contains("RoomAction.DISABLE_ENCRYPTION -> h.setEncrypted(false)"))
        assertTrue(core.contains("RoomAction.RESET_ROOM_KEY -> h.resetEncryptionKey()"))
    }
}
