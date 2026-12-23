package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.RoomSettings
import io.github.sokolcloud.rustket.ffi.RoomSettingsChanges
import io.github.sokolcloud.rustket.waitUntil
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * The room's settings form: its fields from the record and each lock, Save only on a difference
 * and sending only what differs (texts exactly as typed), the question before a type change,
 * each outcome with the form rebuilt from the record read again (the user's edits kept after a
 * refusal or an unknown outcome), "Discard changes?", a form restored with the user's edits,
 * one call per tap never repeated, the saved state and nothing of the room's texts written out.
 */
class RoomSettingsTest {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val posted = CopyOnWriteArrayList<LocalizedText>()
    private val sent = CopyOnWriteArrayList<RoomSettingsChanges>()
    private val reads = AtomicInteger()

    @Volatile private var record: RoomSettings = roomSettings()

    @Volatile private var readAnswer: suspend () -> RoomSettings = { record }

    @Volatile private var saveAnswer: suspend (RoomSettingsChanges) -> Unit = {}

    @After
    fun stop() = scope.cancel()

    private fun child() = CoroutineScope(scope.coroutineContext + SupervisorJob(scope.coroutineContext[Job]))

    private fun form(start: SettingsEdits = SettingsEdits()) = RoomSettingsForm(
        OpenRoom("s", "R"),
        child(),
        read = {
            reads.incrementAndGet()
            readAnswer()
        },
        readNow = {
            reads.incrementAndGet()
            readAnswer()
        },
        save = { c ->
            sent += c
            saveAnswer(c)
        },
        log = {},
        // The app's scope: a save outlives the form.
        actionScope = scope,
        post = { posted += it },
        start = start,
    )

    private suspend fun ready(f: RoomSettingsForm) = f.state.await("read") { it.values != null }

    @Test
    fun theFieldsComeFromTheRecordAndALockedFieldCannotBeEdited() = runBlocking<Unit> {
        record = roomSettings(
            name = "general",
            topic = "a topic",
            announcement = "news",
            description = "about",
            private = true,
            readOnly = true,
            reactWhenReadOnly = true,
            hideSystemMessages = true,
            locks = settingLocks(topic = true, private = true, hideSystemMessages = true),
        )
        val f = form()
        val s = ready(f)
        assertEquals(SettingsValues("general", "a topic", "news", "about", true, true, true, true), s.values)
        assertTrue(SettingsRules.reactShown(s.values!!))
        // Each locked field stays as the record has it.
        f.topic("changed")
        f.private(false)
        f.hideSystemMessages(false)
        assertEquals(s.values, f.state.value.values)
        assertTrue(f.state.value.edits.isEmpty)
        // An unlocked one follows the user.
        f.announcement("more news")
        assertEquals("more news", f.state.value.values!!.announcement)
        // Read-only off: reacting while read-only is not shown.
        f.readOnly(false)
        assertFalse(SettingsRules.reactShown(f.state.value.values!!))
        // Each lock by its field.
        val all = settingLocks(true, true, true, true, true, true, true, true)
        assertTrue(SettingField.entries.all { SettingsRules.locked(all, it) })
        assertTrue(SettingField.entries.none { SettingsRules.locked(settingLocks(), it) })
        // A locked field is never among the edits, even when a value differs.
        val locked = roomSettings(name = "a", locks = settingLocks(name = true))
        assertTrue(SettingsRules.edits(locked, SettingsValues.of(locked).copy(name = "b")).isEmpty)
    }

    @Test
    fun saveIsOfferedOnlyOnADifferenceAndSendsOnlyWhatDiffers() = runBlocking<Unit> {
        record = roomSettings(name = "general", topic = "t", readOnly = false, hideSystemMessages = false)
        val f = form()
        ready(f)
        assertFalse(SettingsRules.canSave(f.state.value))
        f.topic("t2")
        assertTrue(SettingsRules.canSave(f.state.value))
        // Back to the record's value: nothing differs.
        f.topic("t")
        assertFalse(SettingsRules.canSave(f.state.value))
        f.save()
        f.name("general2")
        f.hideSystemMessages(true)
        f.save()
        waitUntil("sent") { sent.size == 1 }
        assertEquals(RoomSettingsChanges(name = "general2", hideSystemMessages = true), sent.single())
    }

    @Test
    fun aTextGoesOutExactlyAsTypedAndComesInExactlyAsTheRoomHasIt() = runBlocking<Unit> {
        val own = "Rules:\n\n\t- one\n    indented code\r\n\n  last line with a trailing space "
        record = roomSettings(description = own, topic = " lead and trail ")
        val f = form()
        val s = ready(f)
        // Prefilled as the record gives it.
        assertEquals(own, s.values!!.description)
        assertEquals(" lead and trail ", s.values!!.topic)
        val typed = "Rules:\n\n\t- one\n\t- two\n    indented code\r\n\n\n  last line with a trailing space \n"
        f.description(typed)
        f.save()
        waitUntil("sent") { sent.size == 1 }
        assertEquals(RoomSettingsChanges(description = typed), sent.single())
        // A white-space-only change is a change, and it goes out as it is.
        assertEquals(SettingsEdits(topic = " lead and trail  "), SettingsRules.edits(record, SettingsValues.of(record).copy(topic = " lead and trail  ")))
    }

    @Test
    fun aTextIsCutAtTheFacadesLimitsNeverInsideAPairAndSentAsCut() = runBlocking<Unit> {
        val f = form()
        ready(f)
        // The limit plus one code point becomes the limit (the field shows the same cut: ui/Settings.kt).
        f.name("n".repeat(SettingsRules.MAX_NAME + 1))
        assertEquals("n".repeat(SettingsRules.MAX_NAME), f.state.value.values!!.name)
        f.description("d".repeat(SettingsRules.MAX_TEXT + 1))
        assertEquals("d".repeat(SettingsRules.MAX_TEXT), f.state.value.values!!.description)
        // A surrogate pair at the edge: kept whole when it is the last code point that fits ...
        val pair = "😀"
        val fits = "t".repeat(SettingsRules.MAX_TEXT - 1) + pair
        f.topic(fits + "x")
        assertEquals(fits, f.state.value.values!!.topic)
        // ... and dropped whole when it is the one past the limit.
        val full = "a".repeat(SettingsRules.MAX_TEXT)
        f.announcement(full + pair)
        assertEquals(full, f.state.value.values!!.announcement)
        // Exactly the limit passes unchanged (in code points, longer in UTF-16 units).
        val exact = pair.repeat(SettingsRules.MAX_NAME)
        f.name(exact)
        assertEquals(exact, f.state.value.values!!.name)
        // Save sends what the fields hold: the cut texts.
        f.save()
        waitUntil("sent") { sent.size == 1 }
        assertEquals(RoomSettingsChanges(name = exact, topic = fits, announcement = full, description = "d".repeat(SettingsRules.MAX_TEXT)), sent.single())
    }

    @Test
    fun aCharacterTypedIntoATextAtItsLimitNeverCutsItsEnd() = runBlocking<Unit> {
        val full = "0123456789".repeat(SettingsRules.MAX_TEXT / 10).take(SettingsRules.MAX_TEXT)
        record = roomSettings(description = full)
        val f = form()
        ready(f)
        val middle = SettingsRules.MAX_TEXT / 2
        f.description(full.substring(0, middle) + "X" + full.substring(middle))
        assertEquals(full, f.state.value.values!!.description)
        assertEquals(SettingsEdits(), SettingsRules.edits(record, f.state.value.values!!))
        assertFalse(SettingsRules.canSave(f.state.value))
    }

    @Test
    fun aTypeChangeAsksFirstAndIsSentOnlyOnYes() = runBlocking<Unit> {
        record = roomSettings(private = false)
        val f = form()
        ready(f)
        f.private(true)
        f.save()
        assertEquals(SettingsAsk.MAKE_PRIVATE, f.state.value.asking)
        assertFalse(SettingsRules.canSave(f.state.value))
        f.confirm(false)
        assertNull(f.state.value.asking)
        // A window in which a send would show.
        Thread.sleep(100)
        assertTrue(sent.isEmpty())
        f.save()
        f.confirm(true)
        waitUntil("sent") { sent.size == 1 }
        assertEquals(RoomSettingsChanges(private = true), sent.single())
        // The other way round asks the other question.
        assertEquals(SettingsAsk.MAKE_PUBLIC, SettingsRules.ask(SettingsEdits(private = false)))
        assertNull(SettingsRules.ask(SettingsEdits(name = "x")))
    }

    @Test
    fun anOkClosesTheFormWithTheRecordReadAgain() = runBlocking<Unit> {
        record = roomSettings(name = "a", topic = "t")
        val f = form()
        ready(f)
        f.name("b")
        saveAnswer = { record = roomSettings(name = "b", topic = "t") }
        f.save()
        val s = f.state.await("saved") { it.saved }
        assertFalse(s.busy)
        assertEquals("b", s.record!!.name)
        assertEquals(SettingsValues.of(record), s.values)
        assertTrue(s.edits.isEmpty)
        // Read when it opened and once after the save.
        assertEquals(2, reads.get())
        waitUntil("said") { posted.size == 1 }
        assertEquals(text("room_panel.room_saved"), posted.single())
        // Saved: Back passes, Save is not offered.
        assertFalse(f.holdLeave())
        assertFalse(SettingsRules.canSave(s))
    }

    @Test
    fun aRefusedNameIsSaidUnderItsFieldAndTheEditsStay() = runBlocking<Unit> {
        for ((refusal, sentence) in listOf(Refusal.NAME_TAKEN to "room_panel.err_duplicate_name", Refusal.NAME_INVALID to "room_panel.err_invalid_name")) {
            record = roomSettings(name = "a", topic = "t", description = "d")
            val f = form()
            ready(f)
            f.name("taken")
            f.topic("mine")
            // The server saved the topic before it refused the name; somebody changed the description meanwhile.
            saveAnswer = {
                record = roomSettings(name = "a", topic = "mine", description = "theirs")
                throw FfiException.Refused(refusal)
            }
            f.save()
            val s = f.state.await("refused $refusal") { !it.busy && it.nameLine != null }
            assertEquals(text(sentence), s.nameLine)
            // Also right above Save, where the tap was.
            assertEquals(CardLine(text(sentence), error = true), SettingsRules.aboveSave(s))
            assertNull(s.line)
            assertFalse(s.saved)
            // The user's edits stay; the field not edited shows what the room holds now.
            assertEquals("taken", s.values!!.name)
            assertEquals("mine", s.values!!.topic)
            assertEquals("theirs", s.values!!.description)
            // "Differs" against the record read again: only the name is still to save.
            assertEquals(SettingsEdits(name = "taken"), s.edits)
            assertTrue(SettingsRules.canSave(s))
            // Typing in the name clears its line.
            f.name("free")
            assertNull(f.state.value.nameLine)
            assertTrue(posted.isEmpty())
            f.close()
            sent.clear()
        }
    }

    @Test
    fun aRefusedSaveThatSavedSomeFieldsSaysSoBesideTheRefusal() = runBlocking<Unit> {
        // The pure rule: a field sent that no longer differs after the re-read was saved.
        assertTrue(SettingsRules.partlySaved(SettingsEdits(name = "x", announcement = "y"), SettingsEdits(name = "x")))
        assertFalse(SettingsRules.partlySaved(SettingsEdits(name = "x", announcement = "y"), SettingsEdits(name = "x", announcement = "y")))
        assertFalse(SettingsRules.partlySaved(SettingsEdits(readOnly = true), SettingsEdits(readOnly = true)))
        assertTrue(SettingsRules.partlySaved(SettingsEdits(readOnly = true, private = true), SettingsEdits(private = true)))
        // The server took the announcement, then refused the name.
        record = roomSettings(name = "a", announcement = "old")
        val f = form()
        ready(f)
        f.name("taken")
        f.announcement("new")
        saveAnswer = {
            record = roomSettings(name = "a", announcement = "new")
            throw FfiException.Refused(Refusal.NAME_TAKEN)
        }
        f.save()
        val s = f.state.await("refused") { !it.busy && it.nameLine != null }
        assertEquals(text("room_panel.err_duplicate_name"), s.nameLine)
        assertTrue(s.partlySaved)
        assertResolvable(text("mobile.settings.partly_saved"))
        assertEquals(SettingsEdits(name = "taken"), s.edits)
        f.close()
        // Refused with nothing saved: nothing more is said.
        record = roomSettings(name = "a", announcement = "old")
        val g = form()
        ready(g)
        g.name("taken")
        g.announcement("new")
        saveAnswer = { throw FfiException.Refused(Refusal.NAME_TAKEN) }
        g.save()
        assertFalse(g.state.await("refused") { !it.busy && it.nameLine != null }.partlySaved)
        g.close()
        // Not connected: nothing was sent, nothing is said, whatever the record read again shows.
        record = roomSettings(topic = "t")
        val h = form()
        ready(h)
        h.topic("mine")
        saveAnswer = {
            record = roomSettings(topic = "mine")
            throw FfiException.NotConnected()
        }
        h.save()
        assertFalse(h.state.await("not connected") { !it.busy && it.line != null }.partlySaved)
        h.close()
    }

    @Test
    fun eachOtherOutcomeHasItsSentenceAndKeepsTheEdits() = runBlocking<Unit> {
        val cases = listOf(
            FfiException.Refused(Refusal.NOT_ALLOWED) to "admin.not_allowed",
            FfiException.NotConnected() to "mobile.admin.not_connected",
            FfiException.Network("down") to "mobile.settings.maybe_saved",
            FfiException.Timeout() to "mobile.settings.maybe_saved",
            FfiException.Server("500") to "mobile.settings.maybe_saved",
            FfiException.RateLimited(1000u) to "mobile.settings.maybe_saved",
            FfiException.Internal("panic") to "mobile.settings.maybe_saved",
        )
        for ((e, sentence) in cases) {
            record = roomSettings(topic = "t", announcement = "a")
            val f = form()
            ready(f)
            f.topic("mine")
            saveAnswer = { throw e }
            f.save()
            val s = f.state.await("answered ${e.javaClass.simpleName}") { !it.busy && it.line != null }
            assertEquals(text(sentence), s.line)
            assertTrue(s.lineError)
            assertNull(s.nameLine)
            assertEquals("mine", s.values!!.topic)
            assertEquals(SettingsEdits(topic = "mine"), s.edits)
            f.close()
        }
        // One call per tap: never repeated by the form.
        assertEquals(cases.size, sent.size)
        assertTrue(posted.isEmpty())
        // A save that may have happened and did: the record read again has the user's value,
        // nothing differs any more.
        record = roomSettings(topic = "t")
        val f = form()
        ready(f)
        f.topic("mine")
        saveAnswer = {
            record = roomSettings(topic = "mine")
            throw FfiException.Timeout()
        }
        f.save()
        val s = f.state.await("unknown") { !it.busy && it.line != null }
        assertEquals(text("mobile.settings.maybe_saved"), s.line)
        assertEquals("mine", s.values!!.topic)
        assertTrue(s.edits.isEmpty)
        assertFalse(SettingsRules.canSave(s))
    }

    @Test
    fun oneSaveAtATimeAndTheFormIsBusyMeanwhile() = runBlocking<Unit> {
        val f = form()
        ready(f)
        f.topic("x")
        val gate = CompletableDeferred<Unit>()
        saveAnswer = {
            gate.await()
            throw FfiException.Network("down")
        }
        f.save()
        waitUntil("asked") { sent.size == 1 }
        // A second tap, edits and Back while it runs: nothing.
        f.save()
        f.topic("y")
        assertTrue(f.holdLeave())
        assertNull(f.state.value.asking)
        assertEquals("x", f.state.value.values!!.topic)
        gate.complete(Unit)
        f.state.await("idle") { !it.busy }
        assertEquals(1, sent.size)
    }

    @Test
    fun backWithUnsavedEditsAsksFirst() = runBlocking<Unit> {
        record = roomSettings(topic = "t")
        val f = form()
        ready(f)
        // Nothing changed: Back passes.
        assertFalse(f.holdLeave())
        f.topic("mine")
        assertTrue(f.holdLeave())
        assertEquals(SettingsAsk.DISCARD, f.state.value.asking)
        // Keep editing: the edits stay.
        assertFalse(f.answerDiscard(false))
        assertNull(f.state.value.asking)
        assertEquals("mine", f.state.value.values!!.topic)
        // Discard: the form may close, with the record's values.
        assertTrue(f.holdLeave())
        assertTrue(f.answerDiscard(true))
        assertEquals("t", f.state.value.values!!.topic)
        assertFalse(f.holdLeave())
        assertTrue(sent.isEmpty())
    }

    @Test
    fun aClosedFormsSaveGoesOnAndSaysHowItEnded() = runBlocking<Unit> {
        val f = form()
        ready(f)
        f.topic("x")
        val gate = CompletableDeferred<Unit>()
        saveAnswer = {
            gate.await()
            throw FfiException.Network("down")
        }
        f.save()
        waitUntil("asked") { sent.size == 1 }
        val before = reads.get()
        f.close()
        gate.complete(Unit)
        waitUntil("said") { posted.size == 1 }
        assertEquals(text("mobile.settings.maybe_saved"), posted.single())
        // Gone: not read again.
        assertEquals(before, reads.get())
        assertEquals(1, sent.size)
    }

    @Test
    fun aRestoredFormShowsTheUsersEditsOverTheRecordAndSendsNothing() = runBlocking<Unit> {
        record = roomSettings(name = "a", topic = "now", description = "d", locks = settingLocks(description = true))
        val start = SettingsEdits(topic = "mine\n\tkept", description = "not editable now", readOnly = true)
        val f = form(start)
        // Before the record is read: the edits it started with (saved again unchanged).
        val s = ready(f)
        assertEquals("mine\n\tkept", s.values!!.topic)
        assertTrue(s.values!!.readOnly)
        // Locked now: the record's.
        assertEquals("d", s.values!!.description)
        assertEquals(SettingsEdits(topic = "mine\n\tkept", readOnly = true), s.edits)
        assertEquals(s.edits, f.edits())
        assertFalse(s.busy)
        // A window in which a send would show.
        Thread.sleep(100)
        assertTrue(sent.isEmpty())
        assertEquals(1, reads.get())
        // A restored form whose record has not come yet keeps its edits for the next saved state.
        val pending = CompletableDeferred<RoomSettings>()
        readAnswer = { pending.await() }
        val g = form(start)
        assertEquals(start, g.edits())
        g.close()
    }

    @Test
    fun aRestoredFormAsksBeforeItsEditsGoAlsoBeforeItsRecordIsRead() = runBlocking<Unit> {
        val pending = CompletableDeferred<RoomSettings>()
        readAnswer = { pending.await() }
        // A form without edits whose record has not come: Back passes.
        val plain = form()
        waitUntil("asked") { reads.get() == 1 }
        assertFalse(plain.holdLeave())
        plain.close()
        // Restored with edits, its record not back yet: Back asks first.
        val f = form(SettingsEdits(topic = "mine"))
        waitUntil("asked again") { reads.get() == 2 }
        assertTrue(f.holdLeave())
        assertEquals(SettingsAsk.DISCARD, f.state.value.asking)
        // Keep editing: the edits stay for the record when it comes.
        assertFalse(f.answerDiscard(false))
        assertEquals(SettingsEdits(topic = "mine"), f.edits())
        pending.complete(record)
        assertEquals("mine", ready(f).values!!.topic)
        // Discard before the record: the form may close.
        readAnswer = { CompletableDeferred<RoomSettings>().await() }
        val g = form(SettingsEdits(topic = "mine"))
        assertTrue(g.holdLeave())
        assertTrue(g.answerDiscard(true))
        assertTrue(sent.isEmpty())
    }

    @Test
    fun aFailedReadIsSaidWithRetry() = runBlocking<Unit> {
        readAnswer = { throw FfiException.NotConnected() }
        val f = form()
        f.state.await("failed") { it.loadError != null }
        assertNull(f.state.value.values)
        readAnswer = { record }
        f.load()
        ready(f)
        assertNull(f.state.value.loadError)
    }

    @Test
    fun theSavedStateKeepsOnlyTheFormOnTopAndNothingOfTheRoomIsWrittenOut() = runBlocking<Unit> {
        val room = OpenRoom("s", "R")
        val edits = SettingsEdits(name = "secret name", description = "secret text")
        val onTop = NavState(selected = "s", room = room, panels = OpenPanels("s", "R", listOf(PanelKind.DETAILS, PanelKind.EDIT)))
        assertEquals(edits, SavedNav.of(onTop, settings = edits).settings)
        // Not on top, or nothing changed: nothing kept.
        val details = onTop.copy(panels = OpenPanels("s", "R", listOf(PanelKind.DETAILS)))
        assertNull(SavedNav.of(details, settings = edits).settings)
        assertNull(SavedNav.of(onTop, settings = SettingsEdits()).settings)
        // No text of the room in a `toString`.
        record = roomSettings(name = "secret name", topic = "secret topic", description = "secret text")
        val f = form()
        ready(f)
        f.announcement("secret announcement")
        val written = listOf(f.toString(), f.state.value.toString(), f.state.value.values.toString(), f.edits().toString(), edits.toString())
        for (w in written) assertFalse(w, w.contains("secret"))
    }

    @Test
    fun saveStaysOnUnderItsOwnQuestion() = runBlocking<Unit> {
        record = roomSettings(name = "a", private = false)
        val f = form()
        ready(f)
        assertFalse(SettingsRules.offersSave(f.state.value))
        f.private(true)
        f.save()
        val s = f.state.value
        assertEquals(SettingsAsk.MAKE_PRIVATE, s.asking)
        // It takes no tap, and is not turned off: that would lose the keyboard's focus.
        assertFalse(SettingsRules.canSave(s))
        assertTrue(SettingsRules.offersSave(s))
        assertFalse(SettingsRules.offersSave(s.copy(busy = true)))
        assertFalse(SettingsRules.offersSave(s.copy(saved = true)))
    }

    @Test
    fun whatStandsAboveSaveIsTheLastOutcome() {
        val line = text("mobile.settings.maybe_saved")
        assertNull(SettingsRules.aboveSave(SettingsState()))
        assertEquals(CardLine(line, error = true), SettingsRules.aboveSave(SettingsState(line = line, lineError = true)))
        assertEquals(CardLine(line, error = false), SettingsRules.aboveSave(SettingsState(line = line)))
        val name = text("room_panel.err_duplicate_name")
        assertEquals(CardLine(name, error = true), SettingsRules.aboveSave(SettingsState(nameLine = name)))
    }
}
