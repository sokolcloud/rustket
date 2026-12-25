package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.Delivery
import io.github.sokolcloud.rustket.ffi.EncryptedMark
import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.SendAvailability
import io.github.sokolcloud.rustket.ffi.SendEncryption
import io.github.sokolcloud.rustket.ffi.UnencryptedReason
import io.github.sokolcloud.rustket.ffi.UploadAvailability
import io.github.sokolcloud.rustket.ffi.UploadRow
import io.github.sokolcloud.rustket.ffi.UploadState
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
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** The question before unencrypted text goes into a room that was encrypted, and the open lock. */
class EncryptionQuestionTest {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val room = FakeRoom()
    private val posted = CopyOnWriteArrayList<LocalizedText>()

    @After
    fun stop() = scope.cancel()

    private fun open(): RoomSession {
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
        )
        s.start { true }
        runBlocking { s.phase.await("open") { it == RoomPhase.Open } }
        return s
    }

    private fun ask(why: UnencryptedReason, keyLocked: Boolean = false) = SendAvailability.AskUnencrypted(why, keyLocked)

    @Test
    fun theQuestionStandsWhereTheComposerStands() {
        val expected = mapOf(
            UnencryptedReason.ROOM_OFF to "e2e.ask_room_off",
            UnencryptedReason.SERVER_OFF to "e2e.ask_server_off",
            UnencryptedReason.NO_KEY to "e2e.ask_no_key",
        )
        for (why in UnencryptedReason.entries) {
            for (locked in listOf(false, true)) {
                val q = EncryptionRules.question(ask(why, locked))!!
                assertEquals(why, q.why)
                assertEquals(text(expected.getValue(why)), q.text)
                val help = if (locked) "e2e.ask_key_password" else "e2e.ask_key_member"
                assertEquals("$why $locked", text(help).takeIf { why == UnencryptedReason.NO_KEY }, q.help)
                listOfNotNull(q.text, q.help).forEach(::assertResolvable)
            }
            // No file is attached there either.
            assertFalse(AttachRules.shown(UploadAvailability.ALLOWED, ask(why), editing = false))
        }
        for (send in allSendAvailability.filter { it !is SendAvailability.AskUnencrypted }) assertNull("$send", EncryptionRules.question(send))
    }

    /** Red without the time, or with one that counts on while something stands over the button. */
    @Test
    fun theButtonTakesNoTapInItsFirstMoments() {
        var now = 5_000L
        val arming = QuestionArming { now }
        assertFalse("not in sight yet", arming.takesTap())
        arming.seen(true)
        now += QuestionArming.ARM_MS - 1
        assertFalse(arming.takesTap())
        // Told again that it is in sight (the keyboard came or went): the time goes on.
        arming.seen(true)
        now += 1
        assertTrue(arming.takesTap())
        // A sheet over it, and away again.
        arming.seen(false)
        now += 60_000
        assertFalse(arming.takesTap())
        arming.seen(true)
        assertFalse(arming.takesTap())
        now += QuestionArming.ARM_MS
        assertTrue(arming.takesTap())
        assertEquals(800L, QuestionArming.ARM_MS)
    }

    @Test
    fun whatIsTypedStaysWhileTheQuestionIsOpenAndAfter() {
        val composer = Composer()
        composer.type("sloeberry")
        for (why in UnencryptedReason.entries) assertNull(composer.begin(ask(why)))
        assertEquals("sloeberry", composer.state.value.text)
        assertFalse(composer.state.value.sending)
        // Over a rotation in the session's own composer, over the process's death in the saved state.
        val session = open()
        session.composer.type("sloeberry")
        room.publish(timeline(send = ask(UnencryptedReason.ROOM_OFF)))
        assertEquals("sloeberry", session.composer.state.value.text)
        val screen = java.io.File("src/main/kotlin/io/github/sokolcloud/rustket/ui/RoomScreen.kt").readText()
        assertTrue("the panel shows the composer's own text", screen.contains("QuestionPanel(question, state.text, session, "))
        val again = Composer()
        again.restore(composer.state.value.text)
        assertEquals("sloeberry", again.state.value.text)
        // The yes changes nothing of it: the person sends it.
        assertEquals("sloeberry", composer.begin(SendAvailability.Allowed)!!.text)
    }

    @Test
    fun theYesNamesTheReasonThePersonSaw() = runBlocking {
        val gate = CompletableDeferred<Unit>()
        room.agreeAnswer = { gate.await() }
        val s = open()
        var after = 0
        s.writeUnencrypted(UnencryptedReason.SERVER_OFF) { after++ }
        s.agreeing.await("under way") { it }
        // One at a time.
        s.writeUnencrypted(UnencryptedReason.SERVER_OFF) { after++ }
        gate.complete(Unit)
        s.agreeing.await("answered") { !it }
        assertEquals(1, after)
        assertEquals(listOf("agree:SERVER_OFF"), room.calls.filter { it.startsWith("agree") })
        assertTrue(posted.isEmpty())

        // A question that is not open any more: said, and nothing follows.
        val refuse = CompletableDeferred<Unit>()
        room.agreeAnswer = { refuse.await(); throw FfiException.Refused(Refusal.ENCRYPTION_CHANGED) }
        s.writeUnencrypted(UnencryptedReason.ROOM_OFF) { after++ }
        s.agreeing.await("under way") { it }
        refuse.complete(Unit)
        s.agreeing.await("answered") { !it }
        assertEquals(listOf(text("mobile.refusal.encryption_changed")), posted.toList())
        assertEquals(1, after)
        assertResolvable(posted.first())
    }

    @Test
    fun whatWaitsSaysWhy() {
        val required = ErrorInfo(ErrorKind.EncryptionRequired, null)
        val sealed = listOf(text("room_timeline.not_sent"), text("mobile.e2e.only_encrypted"))
        val failed = Delivery.Failed(required)
        assertEquals(sealed, RowTexts.failed(failed, ask(UnencryptedReason.ROOM_OFF)))
        assertEquals(sealed, RowTexts.failed(failed, SendAvailability.Allowed, encrypts = false))
        assertEquals(text("e2e.composer_unavailable"), RowTexts.failed(failed, SendAvailability.Allowed, encrypts = true)[1])
        fun line(asks: Boolean) = UploadStrip.lines(
            listOf(UploadRow("u1", "a.pdf", 3u, 0u, UploadState.Failed(required), asks)),
            ask(UnencryptedReason.ROOM_OFF),
            10L,
        ).single().failed
        assertEquals(FileProblem.Said(text("cache.waiting_ask")), line(asks = true))
        assertEquals(FileProblem.Said(text("mobile.e2e.file_not_encrypted")), line(asks = false))
        // "Retry", a send, an edit and a command, each refused while the question is open.
        val first = text("mobile.e2e.answer_first")
        val e = FfiException.EncryptionRequired()
        val send = ask(UnencryptedReason.NO_KEY)
        assertEquals(first, SendText.failure(e, send))
        assertEquals(first, SendText.commandFailure(e, send))
        assertEquals(first, UploadText.callRefusal(e, send, asks = true))
        assertEquals(text("mobile.e2e.file_not_encrypted"), UploadText.callRefusal(e, send, asks = false))
        (sealed + first + text("cache.waiting_ask")).forEach(::assertResolvable)
    }

    @Test
    fun theEmptyFieldSaysThatItIsNotEncrypted() {
        for (sending in SendEncryption.entries) {
            val plain = sending == SendEncryption.AGREED || sending == SendEncryption.NOT_ENCRYPTED
            val room = EncryptionRules.fieldHint(sending, "general", thread = false)
            val thread = EncryptionRules.fieldHint(sending, "general", thread = true)
            if (plain) {
                assertEquals(text("room_composer.placeholder_room_readable", "room" to "general"), room)
                assertEquals(text("room_composer.placeholder_thread_readable"), thread)
            } else {
                assertEquals(text("room_composer.placeholder"), room)
                assertEquals(room, thread)
            }
            listOf(room, thread).forEach(::assertResolvable)
        }
    }

    /** Whether a row was decrypted, or came unencrypted, is the facade's word. */
    @Test
    fun plainMessagesCarryTheOpenLock() {
        val row = message("a", 1)
        assertNull(EncryptionRules.lock(row))
        assertEquals(RowLock.OPEN, EncryptionRules.lock(row.copy(openLock = true)))
        assertEquals(RowLock.CLOSED, EncryptionRules.lock(row.copy(encrypted = EncryptedMark.DECRYPTED)))
        assertEquals(text("e2e.msg_not_encrypted"), EncryptionRules.lockLabel(RowLock.OPEN))
        assertEquals(text("e2e.encrypted_message"), EncryptionRules.lockLabel(RowLock.CLOSED))
        RowLock.entries.map(EncryptionRules::lockLabel).forEach(::assertResolvable)
        // Beside the time or the text, never on a line of its own, in the time's grey.
        val source = java.io.File("src/main/kotlin/io/github/sokolcloud/rustket/ui/MessageRow.kt").readText()
        val mark = source.substringAfter("private fun LockMark(").substringBefore("\n}")
        assertTrue(mark.contains("tint = MaterialTheme.colorScheme.onSurfaceVariant"))
        assertEquals(3, Regex("LockMark\\(").findAll(source).count())
    }

    /** The question is read before its button, and what is typed after them; the sheet's button asks too. */
    @Test
    fun theQuestionIsReadBeforeItsButton() {
        val panel = java.io.File("src/main/kotlin/io/github/sokolcloud/rustket/ui/Encryption.kt").readText()
            .substringAfter("fun QuestionPanel(").substringBefore("\n}")
        val order = listOf("QuestionText(question)", "takesTap()) session.writeUnencrypted(question.why)", "                    typed,")
        assertEquals(order.map { panel.indexOf(it) }.sorted(), order.map { panel.indexOf(it) })
        assertTrue(order.all { it in panel })
        val sheet = java.io.File("src/main/kotlin/io/github/sokolcloud/rustket/ui/SendFiles.kt").readText()
        val submit = sheet.substringAfter("val submit = {").substringBefore("\n        }")
        val steps = listOf(
            "agreed == null -> sheet.send()",
            "agreeing || !takesTap() -> Unit",
            "question != null -> session.writeUnencrypted(question.why) { sheet.send(readable) }",
            "else -> sheet.send(readable)",
        )
        assertEquals(steps, submit.lines().map(String::trim).filter { "->" in it })
        // No other way of the sheet (the keyboard's) agrees to anything.
        assertTrue(submit.contains("val readable = FileRoute.readableBySend(question?.why, encryption)"))
        assertEquals(2, sheet.split("sheet.send(readable)").size - 1)
        assertFalse(sheet.contains("readable = true"))
        assertTrue(sheet.contains("rememberQuestionArming(agreed, clock)"))
    }
}
