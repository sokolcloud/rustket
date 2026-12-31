package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.SendAvailability
import io.github.sokolcloud.rustket.waitUntil
import java.time.ZoneId
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * The button beside the field, which sends or saves an edit: `mobile/rules/save-button.json`, the
 * table shared with the iPhone app (docs/mobile.md, "Rule tables"), and presses of it one after the other.
 */
class SaveButtonTest {
    private val table by lazy { RuleTable("save-button.json", "taps", "bases") }
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val posted = CopyOnWriteArrayList<LocalizedText>()
    private val room = FakeRoom()
    private val now = AtomicLong(10_000)
    private val composer = Composer(now::get)

    @After
    fun stop() = scope.cancel()

    private fun JsonMembers.drawn(name: String): ButtonDrawn =
        JsonMembers(value(name), name).run { ButtonDrawn(textOrNull("editing"), long("failures")).also { end() } }

    @Test
    fun whichPressCounts() = table.run("taps") { case ->
        case.bool("counts") to ButtonRules.counts(case.drawn("now"), case.drawn("drawn"), case.longOrNull("ms"))
    }

    /** What the next save replaces; [open]: the edit goes on; [says]: the field says that the text was changed elsewhere. */
    private data class Next(val open: Boolean, val after: String?, val says: Boolean)

    /**
     * The field is read-only while a save is under way here: the cases of a text typed on meanwhile are
     * named; they end as if nothing was typed, a saved edit is over.
     */
    @Test
    fun whatTheNextSaveReplaces() {
        val changed = text("mobile.composer.edit_changed")
        val notHere = mutableListOf<String>()
        val name = table.cases("bases").map { it.name }.iterator()
        table.run("bases") { case ->
            val case0 = name.next()
            val base = case.textOrNull("base")
            val typed = case.text("text")
            val outcome = case.text("outcome")
            val typedOn = case.bool("typedOn")
            val wanted = Next(case.bool("open"), case.textOrNull("after"), case.bool("says"))
            val c = Composer(now::get)
            c.restoreEdit(SavedEdit("m", typed, true, "start", base))
            if (outcome != "restored") {
                now.addAndGet(ButtonRules.REST_MS)
                val out = c.beginSave()!!
                assertEquals(case0, base, out.base)
                if (typedOn) {
                    c.type("typed on")
                    assertEquals("$case0: read-only while it is saved", typed, c.state.value.text)
                }
                when (outcome) {
                    "saved" -> c.editSaved(out)
                    "changedMeanwhile" -> c.editRefused(out, changed, changedElsewhere = true)
                    "refused" -> c.editRefused(out, text("admin.not_allowed"))
                    "notConnected" -> c.editRefused(out, text("mobile.admin.not_connected"))
                    "lost" -> c.editRefused(out, text("mobile.action.maybe_done"))
                    else -> RuleTable.unknown("outcome", outcome)
                }
            }
            val s = c.state.value
            now.addAndGet(ButtonRules.REST_MS)
            val given = Next(s.editing != null, c.beginSave()?.base, s.error == changed)
            if (typedOn) {
                notHere += case0
                val here = if (outcome == "saved") Next(open = false, after = null, says = false) else wanted
                assertEquals("$case0: nothing was typed here", here, given)
                wanted to wanted
            } else {
                wanted to given
            }
        }
        assertEquals(
            listOf(
                "saved, and the person typed on: the saved text, trimmed",
                "saved without a base, and the person typed on: the leave to replace was good for one save",
                "changed elsewhere, and the person typed on: the next save replaces what is there",
                "refused, and the person typed on: the base stays, not the refused text",
                "no connection, and the person typed on: the base stays",
                "the answer was lost, and the person typed on: the base stays",
            ),
            notHere,
        )
    }

    private fun opened(): RoomSession {
        val s = RoomSession(
            OpenRoom("S", "R"),
            CoroutineScope(scope.coroutineContext + SupervisorJob()),
            scope,
            { room.observer = it; room },
            { ZoneId.of("UTC") },
            { posted += it },
            {},
            composer,
            10,
        )
        s.start { true }
        runBlocking { s.phase.await("open") { it == RoomPhase.Open } }
        return s
    }

    /** A press of the button as it was drawn for [state], as the room's page hands it over. */
    private fun RoomSession.press(state: ComposerState): Boolean =
        if (state.editing == null) send(composer, SendAvailability.Allowed, state.button) else actions.save(state.button)

    private val sends: List<String> get() = room.calls.filter { it.startsWith("send:") }
    private val edits: List<String> get() = room.calls.filter { it.startsWith("edit:") }

    private fun edit(s: RoomSession, id: String, words: String): ComposerState = runBlocking {
        // Asked for once: a second one still under way could begin the edit again after its save.
        s.actions.beginEdit(id)
        composer.state.await("editing $id") { it.editing?.id == id }
        now.addAndGet(ButtonRules.REST_MS)
        composer.type(words)
        composer.state.value
    }

    @Test
    fun theSecondTapOnSaveDoesNotSendTheDraft() = runBlocking<Unit> {
        val s = opened()
        composer.type("half a dra")
        val drawn = edit(s, "m", "better")
        assertTrue(s.press(drawn))
        val after = composer.state.await("saved") { it.editing == null }
        assertEquals("half a dra", after.text)
        // Drawn for the edit, however late; drawn for the draft while the button rests.
        assertFalse(s.press(drawn))
        assertFalse(s.press(after))
        now.addAndGet(ButtonRules.REST_MS - 1)
        assertFalse(s.press(drawn))
        assertFalse(s.press(after))
        assertEquals("nothing changed, nothing said", after, composer.state.value)
        assertTrue(posted.isEmpty())
        now.addAndGet(1)
        assertFalse(s.press(drawn))
        assertTrue(after.canSend)
        assertTrue(s.press(after))
        waitUntil("sent") { sends.isNotEmpty() }
        assertEquals("$sends", 1, sends.size)
        assertEquals(1, edits.size)
    }

    @Test
    fun aTextChangedElsewhereIsReplacedOnlyByATapAfterItsSentence() = runBlocking<Unit> {
        val s = opened()
        room.editAnswer = { _, _ -> throw FfiException.Refused(Refusal.CHANGED_MEANWHILE) }
        val drawn = edit(s, "m", "mine")
        assertTrue(s.press(drawn))
        val said = composer.state.await("said") { it.error == text("mobile.composer.edit_changed") }
        assertFalse(s.press(drawn))
        assertFalse(s.press(said))
        now.addAndGet(ButtonRules.REST_MS)
        assertFalse("drawn before the sentence", s.press(drawn))
        assertEquals(said, composer.state.value)
        room.editAnswer = { _, _ -> }
        assertTrue(s.press(said))
        composer.state.await("saved") { it.editing == null }
        assertEquals(2, edits.size)
        assertNull(room.bases.last())
    }

    @Test
    fun aRefusedTextGoesOutAgainOnlyByATapAfterItsSentence() = runBlocking<Unit> {
        val s = opened()
        room.sendAnswer = { throw FfiException.Refused(Refusal.ROOM_NOT_WRITABLE) }
        composer.type("words")
        val drawn = composer.state.value
        assertTrue(s.press(drawn))
        val said = composer.state.await("said") { it.error != null && !it.sending }
        now.addAndGet(ButtonRules.REST_MS)
        assertFalse("drawn before the sentence", s.press(drawn))
        assertEquals(said, composer.state.value)
        assertEquals(1, sends.size)
        room.sendAnswer = { "id" }
        assertTrue(s.press(said))
        composer.state.await("sent") { !it.sending }
        assertEquals("", composer.state.value.text)
        assertEquals(2, sends.size)
    }

    @Test
    fun aRefusedSendRestsTheButtonToo() {
        val c = composer
        c.type("words")
        val drawn = c.state.value.button
        assertNotNull("the first send never waits", c.begin(SendAvailability.Allowed, drawn))
        assertNull("one under way", c.begin(SendAvailability.Allowed, drawn))
        c.refused(text("errors.send_network"))
        assertNull(c.begin(SendAvailability.Allowed, drawn))
        assertNull(c.begin(SendAvailability.Allowed, c.state.value.button))
        now.addAndGet(ButtonRules.REST_MS)
        assertNull(c.begin(SendAvailability.Allowed, drawn))
        assertEquals("words", c.begin(SendAvailability.Allowed, c.state.value.button)?.text)
        // Taken: the next text goes at once.
        c.sent()
        c.type("more")
        assertEquals("more", c.begin(SendAvailability.Allowed, c.state.value.button)?.text)
    }

    @Test
    fun everyOtherOwnerOfTheFieldRestsTheButton() {
        val c = composer
        fun button() = c.state.value.button
        c.type("draft")
        c.beginEdit("m", "one", "one")
        val first = button()
        assertNull("begun", c.beginSave(first))
        now.addAndGet(ButtonRules.REST_MS)
        // The same message again changes nothing, another one does.
        c.beginEdit("m", "one", "one")
        c.beginEdit("n", "two", "two")
        now.addAndGet(ButtonRules.REST_MS)
        assertNull("drawn for the first", c.beginSave(first))
        assertEquals("n", c.beginSave(button())?.id)
        for (end in listOf<() -> Unit>(c::cancelEdit, { c.messageDeleted("n") }, { c.share("shared") })) {
            c.cancelEdit()
            c.beginEdit("n", "two", "two")
            now.addAndGet(ButtonRules.REST_MS)
            end()
            assertNull(c.state.value.editing)
            assertNull(c.begin(SendAvailability.Allowed, button()))
        }
        // An edit back from the saved state too; a restored draft is the first text of its room.
        val back = Composer(now::get)
        back.restoreEdit(SavedEdit("m", "typed", true, "start", "source"))
        assertNull(back.beginSave(back.state.value.button))
        val restored = Composer(now::get)
        restored.restore("draft")
        assertNotNull(restored.begin(SendAvailability.Allowed, restored.state.value.button))
    }
}
