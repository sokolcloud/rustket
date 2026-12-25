package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.RoomClosedReason
import io.github.sokolcloud.rustket.ffi.SendAvailability
import io.github.sokolcloud.rustket.waitUntil
import java.time.ZoneId
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** A slash command sent from the composer: run once after `CommandNotSent`, and each of its outcomes. */
class SlashCommandTest {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val posted = CopyOnWriteArrayList<LocalizedText>()
    private val room = FakeRoom()
    private val marks = CopyOnWriteArrayList<String>()
    private val mark = object : CommandMark {
        override fun begin() {
            marks += "begin"
        }

        override fun end(endedRoom: Boolean) {
            marks += "end:$endedRoom"
        }
    }

    @After
    fun stop() = scope.cancel()

    private fun opened(composer: Composer = Composer(), draftPauseMs: Long = RoomSession.DRAFT_PAUSE_MS): RoomSession {
        val s = RoomSession(
            OpenRoom("S", "R"),
            CoroutineScope(scope.coroutineContext + SupervisorJob()),
            scope,
            { observer ->
                room.observer = observer
                room
            },
            { ZoneId.of("UTC") },
            { posted += it },
            {},
            commandMark = mark,
            composer = composer,
            draftPauseMs = draftPauseMs,
        )
        s.start { true }
        runBlocking { s.phase.await("open") { it == RoomPhase.Open } }
        return s
    }

    private fun commandCalls() = room.calls.filter { it.startsWith("command:") }

    /** Sends [typed] as a command whose run answers with [outcome] once the test lets it; the composer afterwards. */
    private fun run(typed: String, outcome: () -> Unit): ComposerState = runBlocking {
        val s = opened()
        val after = run(s, typed, outcome)
        s.close()
        after
    }

    private fun run(s: RoomSession, typed: String, outcome: () -> Unit): ComposerState = runBlocking {
        val c = Composer()
        room.sendAnswer = { throw FfiException.Refused(Refusal.COMMAND_NOT_SENT) }
        val gate = CompletableDeferred<Unit>()
        room.commandAnswer = {
            gate.await()
            outcome()
        }
        c.type(typed)
        s.send(c, SendAvailability.Allowed)
        waitUntil("command run") { "command:${typed.trim()}" in room.calls }
        // Until it answers: the field stays empty and the button busy.
        assertTrue(c.state.value.sending)
        assertEquals("", c.state.value.text)
        gate.complete(Unit)
        val after = c.state.await("answered") { !it.sending }
        assertEquals("exactly one run", 1, commandCalls().size)
        after
    }

    @Test
    fun aCommandRunsAfterCommandNotSentAndOkEmptiesTheField() = runBlocking<Unit> {
        val s = opened()
        val after = run(s, "  /topic Hello  ") {}
        assertEquals(listOf("send:/topic Hello", "command:/topic Hello", "command answered:/topic Hello"), room.calls.filter { it.startsWith("send") || it.startsWith("command") })
        assertEquals("", after.text)
        assertNull(after.error)
        assertTrue(posted.isEmpty())
        // What it posted is shown as a sent message is: the list goes to its end.
        assertEquals(ScrollTarget.Bottom, s.scroll.await("to the bottom") { it != null }?.target)
        // The room did not end with it: the mark goes once the window for its end has passed.
        waitUntil("mark cleared") { marks.toList() == listOf("begin", "end:false") }
        s.close()
    }

    /** The room is left while the command runs: its text is no draft that a tap would run again. */
    @Test
    fun aCommandUnderWayIsNoDraftWhenTheRoomIsLeft() = runBlocking<Unit> {
        val s = opened()
        val c = s.composer
        room.sendAnswer = { throw FfiException.Refused(Refusal.COMMAND_NOT_SENT) }
        val gate = CompletableDeferred<Unit>()
        room.commandAnswer = { gate.await() }
        c.type("/kick @bob")
        waitUntil("the draft told") { room.coreDraft == "/kick @bob" }
        s.send(c, SendAvailability.Allowed)
        waitUntil("command run") { commandCalls().any { it == "command:/kick @bob" } }
        s.close()
        gate.complete(Unit)
        c.state.await("answered") { !it.sending }
        assertEquals("", room.coreDraft)
        assertEquals("", c.state.value.text)
    }

    /** Runs [typed] in the session's own composer; before it fails, [meanwhile], then the facade gives the text back. */
    private suspend fun fails(s: RoomSession, typed: String, meanwhile: () -> Unit) {
        room.sendAnswer = { throw FfiException.Refused(Refusal.COMMAND_NOT_SENT) }
        val gate = CompletableDeferred<Unit>()
        room.commandAnswer = {
            gate.await()
            // As the facade's `give_back`: in front of a draft set since.
            room.coreDraft = listOf(typed.trim(), room.coreDraft).filter { it.isNotEmpty() }.joinToString("\n")
            throw FfiException.NotConnected()
        }
        s.composer.type(typed)
        s.send(s.composer, SendAvailability.Allowed)
        waitUntil("command run") { commandCalls().isNotEmpty() }
        meanwhile()
        gate.complete(Unit)
        s.composer.state.await("answered") { !it.sending }
    }

    /** The facade and the field both take a failed command back: once, in front of what was typed since. */
    @Test
    fun aFailedCommandComesBackOnceToTheFieldAndTheCore() = runBlocking<Unit> {
        // Only hiding the room and the failure itself tell the core.
        val s = opened(draftPauseMs = 60_000)
        s.screen(true)
        fails(s, "/topic Hello") {
            s.composer.type("typed since")
            s.screen(false)
            assertEquals("typed since", room.coreDraft)
        }
        assertEquals("/topic Hello\ntyped since", s.composer.state.value.text)
        waitUntil("told whole") { room.drafts.lastOrNull() == "/topic Hello\ntyped since" }
        assertEquals("/topic Hello\ntyped since", room.coreDraft)
        // Cleared by hand: no draft is left in the core.
        s.composer.type("")
        waitUntil("cleared") { room.coreDraft == "" }
        s.close()
    }

    /** The room is left before the command fails: opened again, it shows the text once. */
    @Test
    fun aCommandThatFailedAfterTheRoomWasLeftIsThereOnce() = runBlocking<Unit> {
        val s = opened()
        fails(s, " /topic Hello ") { s.close() }
        assertEquals("/topic Hello", room.coreDraft)
        val again = opened(s.composer)
        waitUntil("told") { room.coreDraft == " /topic Hello " }
        assertEquals(" /topic Hello ", again.composer.state.value.text)
        again.close()
        // The next process has the core's draft alone.
        val next = opened()
        next.composer.state.await("the core's draft") { it.text == " /topic Hello " }
        next.close()
    }

    /** The core knows a command before it is sent, also one sent at once; one it knows is not told again. */
    @Test
    fun aCommandIsToldToTheCoreBeforeItIsSent() = runBlocking<Unit> {
        val s = opened()
        val at = CopyOnWriteArrayList<String>()
        room.commandAnswer = {}
        room.sendAnswer = {
            at += room.coreDraft
            throw FfiException.Refused(Refusal.COMMAND_NOT_SENT)
        }
        s.composer.type("/shrug now")
        s.send(s.composer, SendAvailability.Allowed)
        waitUntil("answered") { commandCalls().size == 1 && !s.composer.state.value.sending }
        assertEquals(listOf("/shrug now"), at.toList())
        assertEquals(listOf("/shrug now", ""), room.drafts.toList())
        room.drafts.clear()
        s.composer.type("/shrug later ")
        waitUntil("the draft told") { room.coreDraft == "/shrug later " }
        s.send(s.composer, SendAvailability.Allowed)
        waitUntil("answered") { commandCalls().size == 2 && !s.composer.state.value.sending }
        assertEquals(listOf("/shrug later ", ""), room.drafts.toList())
        s.close()
    }

    @Test
    fun aSendWithQuotesIsNotRunAndKeepsItsSentence() = runBlocking<Unit> {
        val s = opened()
        val c = Composer()
        room.sendAnswer = { throw FfiException.Refused(Refusal.COMMAND_NOT_SENT) }
        c.type("/shrug")
        c.addQuote(QuoteDraft("q1", "bob", "hi"))
        s.send(c, SendAvailability.Allowed)
        val back = c.state.await("refused") { !it.sending }
        assertEquals("/shrug", back.text)
        assertEquals(text("mobile.composer.command_with_quotes"), back.error)
        assertResolvable(back.error!!)
        assertEquals(listOf("q1"), back.quotes.map { it.id })
        assertTrue(commandCalls().isEmpty())
    }

    @Test
    fun aRefusalGivesTheTextBackWithItsSentence() {
        val cases = listOf(
            FfiException.Refused(Refusal.UNKNOWN_COMMAND) to text("mobile.refusal.unknown_command"),
            FfiException.Refused(Refusal.APP_COMMAND) to text("mobile.refusal.app_command"),
            FfiException.Refused(Refusal.NOT_ALLOWED) to text("admin.not_allowed"),
            // Nothing was sent: not connected.
            FfiException.NotConnected() to text("mobile.composer.command_not_connected"),
            // The server refused its parameters (the text's own checks passed at `send`).
            FfiException.InvalidArgument("the server refused the command's parameters") to text("mobile.composer.command_bad_params"),
        )
        for ((e, sentence) in cases) {
            room.calls.clear()
            val after = run("/foo bar") { throw e }
            assertEquals("/foo bar", after.text)
            assertEquals(sentence, after.error)
            assertResolvable(sentence)
        }
    }

    @Test
    fun aFailureAfterWhichItMayHaveRunSaysSoAndIsNotRetried() {
        val cases = listOf(
            FfiException.RateLimited(null),
            FfiException.Network("x"),
            FfiException.Timeout(),
            FfiException.Server("x"),
            // An answer that came whole and was not understood: the server may have run it.
            FfiException.Internal("x"),
            // Signed out or the account ended while it ran: a request sent may still run.
            FfiException.NotSignedIn(),
            FfiException.AccountStopped(),
        )
        for (e in cases) {
            room.calls.clear()
            val after = run("/leave") { throw e }
            assertEquals("/leave", after.text)
            assertEquals(text("mobile.composer.command_may_have_run"), after.error)
            assertResolvable(after.error!!)
        }
    }

    @Test
    fun aCallThatNeverStartedGivesTheTextBackAsNotSent() {
        // The facade answers `UnknownRoom` (and a released handle throws) only before the command
        // reached the server: a `/leave` that ran answers `Ok`.
        for (end in listOf<() -> Unit>({ throw FfiException.UnknownRoom() }, { room.released = true; throw IllegalStateException("released") })) {
            room.calls.clear()
            room.released = false
            val after = run("/leave") { end() }
            assertEquals("/leave", after.text)
            assertEquals(text("room_timeline.not_sent"), after.error)
            assertTrue(posted.isEmpty())
        }
    }

    @Test
    fun aCommandThatEndsTheRoomIsMarkedAsOnesOwnLeave() = runBlocking<Unit> {
        val s = opened()
        // `/leave`: the facade ends the room's handles right after its `Ok`.
        run(s, "/leave") {}
        room.observer!!.onClosed(RoomClosedReason.GONE)
        waitUntil("ended as a leave") { marks.toList() == listOf("begin", "end:true") }
        s.close()
    }

    @Test
    fun aCommandThatFailedClearsTheMark() {
        run("/leave") { throw FfiException.Refused(Refusal.NOT_ALLOWED) }
        assertEquals(listOf("begin", "end:false"), marks.toList())
    }

    @Test
    fun theSentencesOfACommandSentAsAMessage() {
        val notSent = FfiException.Refused(Refusal.COMMAND_NOT_SENT)
        // An edit, a retry, a caption: "Commands cannot be sent as a message."
        assertEquals(text("mobile.refusal.command_not_sent"), SendText.failure(notSent))
        // A send with quotes: removing them lets it run.
        assertEquals(text("mobile.composer.command_with_quotes"), SendText.failure(notSent, quoting = true))
        assertResolvable(SendText.failure(notSent))
    }

    @Test
    fun leavingTheRoomDoesNotStopTheCommand() = runBlocking<Unit> {
        val s = opened()
        val c = Composer()
        room.sendAnswer = { throw FfiException.Refused(Refusal.COMMAND_NOT_SENT) }
        val gate = CompletableDeferred<Unit>()
        room.commandAnswer = { gate.await() }
        c.type("/kick @bob")
        s.send(c, SendAvailability.Allowed)
        waitUntil("command run") { "command:/kick @bob" in room.calls }
        // The room is left while it runs: the call goes on to its answer.
        s.close()
        gate.complete(Unit)
        val after = c.state.await("answered") { !it.sending }
        assertTrue("command answered:/kick @bob" in room.calls)
        assertEquals("", after.text)
        assertNull(after.error)
        assertEquals(1, commandCalls().size)
    }
}
