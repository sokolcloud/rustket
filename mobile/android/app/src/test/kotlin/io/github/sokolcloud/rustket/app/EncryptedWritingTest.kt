package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.Delivery
import io.github.sokolcloud.rustket.ffi.EncryptionBlock
import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.RoomEncryption
import io.github.sokolcloud.rustket.ffi.RoomHeader
import io.github.sokolcloud.rustket.ffi.RoomKeyState
import io.github.sokolcloud.rustket.ffi.SendAvailability
import io.github.sokolcloud.rustket.ffi.SendEncryption
import io.github.sokolcloud.rustket.ffi.UnencryptedReason
import io.github.sokolcloud.rustket.ffi.UploadAvailability
import io.github.sokolcloud.rustket.ffi.UploadRow
import io.github.sokolcloud.rustket.ffi.UploadState
import java.time.ZoneId
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * Writing into an end-to-end encrypted room: the composer's mark per `sending`, no attach where
 * files cannot be encrypted, the refusals of a send, an edit, a command and a file with the typed
 * text kept, a failed encrypted row, and the draft kept as a plain room's (never on disk).
 */
class EncryptedWritingTest {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val appScope = CoroutineScope(scope.coroutineContext + SupervisorJob(scope.coroutineContext[Job]))
    private val posted = CopyOnWriteArrayList<LocalizedText>()
    private val room = FakeRoom()

    @After
    fun stop() = scope.cancel()

    private fun opened(): RoomSession {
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

    private val newRefusals = listOf(
        Refusal.ENCRYPTED_TOO_LARGE to "room_composer.cannot_send_too_long",
        Refusal.EDIT_UNREADABLE to "e2e.edit_unreadable",
        Refusal.EDIT_UNAVAILABLE to "e2e.edit_unavailable",
        Refusal.EDIT_START_UNKNOWN to "mobile.refusal.edit_start_unknown",
        Refusal.CHANGED_MEANWHILE to "mobile.composer.edit_changed",
        Refusal.CATCHING_UP to "mobile.composer.edit_catching_up",
        Refusal.EDIT_PLAINTEXT_REFUSED to "e2e.edit_plaintext_refused",
    )

    @Test
    fun theComposersMarkFollowsSendingOnly() {
        val encrypted = EncryptionRules.sendingMark(SendEncryption.ENCRYPTED, editing = false)
        assertEquals(SendingMark(text("mobile.e2e.composer_encrypted"), encrypted = true), encrypted)
        // An edit keeps its message's own form: no lock claims it is encrypted.
        assertNull(EncryptionRules.sendingMark(SendEncryption.ENCRYPTED, editing = true))
        // Unencrypted into an encrypted room: the desktop's hint, as a line, also over an edit.
        for (editing in listOf(false, true)) {
            assertEquals(
                SendingMark(text("e2e.composer_unencrypted"), encrypted = false),
                EncryptionRules.sendingMark(SendEncryption.NOT_ENCRYPTED, editing),
            )
            assertNull(EncryptionRules.sendingMark(SendEncryption.OFF, editing))
        }
        listOf(text("mobile.e2e.composer_encrypted"), text("e2e.composer_unencrypted")).forEach(::assertResolvable)
    }

    @Test
    fun noAttachWhereFilesCannotBeSent() {
        for (u in UploadAvailability.entries) {
            assertEquals("$u", u == UploadAvailability.ALLOWED, AttachRules.shown(u, SendAvailability.Allowed, editing = false))
        }
        assertFalse(AttachRules.shown(UploadAvailability.ENCRYPTED, SendAvailability.Allowed, editing = false))
    }

    @Test
    fun aFileThatCouldNoLongerBeEncryptedSaysSoAndKeepsRetry() {
        val said = FileProblem.Said(text("mobile.e2e.file_not_encrypted"))
        for (send in listOf(SendAvailability.Allowed, SendAvailability.EncryptionRequired(EncryptionBlock.LOCKED), null)) {
            assertEquals("$send", said, UploadText.of(ErrorInfo(ErrorKind.EncryptionRequired, null), send, 10L))
            // The answer of "Retry" says the same.
            assertEquals("$send", said.text, UploadText.callRefusal(FfiException.EncryptionRequired(), send))
        }
        assertFalse(UploadText.aboutText(ErrorInfo(ErrorKind.EncryptionRequired, null)))
        assertResolvable(said.text)
        // A pending row that failed so: its sentence, and Retry and Discard offered (a failed line).
        val line = UploadStrip.lines(
            listOf(UploadRow("u1", "a.pdf", 3u, 0u, UploadState.Failed(ErrorInfo(ErrorKind.EncryptionRequired, null)))),
            SendAvailability.Allowed,
            10L,
        ).single()
        assertEquals(said, line.failed)
        // Another refusal of a call still says what a message's send would.
        assertEquals(
            text("room_composer.upload.disabled"),
            UploadText.callRefusal(FfiException.Refused(Refusal.UPLOADS_OFF), SendAvailability.Allowed),
        )
        // A refusal for a room that takes no unencrypted file.
        assertEquals(
            FileProblem.Said(text("e2e.files_unencrypted_refused")),
            UploadText.of(ErrorInfo(ErrorKind.Refused(Refusal.FILES_MUST_BE_ENCRYPTED), null), SendAvailability.Allowed, 10L),
        )
    }

    /** A row whose Retry the room refused carries that refusal (facade): its line says the room's sentence. */
    @Test
    fun aRowFailedByARefusedRetrySaysTheRoomsSentence() {
        val cases = listOf(
            ErrorKind.EncryptionRequired to text("mobile.e2e.file_not_encrypted"),
            ErrorKind.Refused(Refusal.FILES_MUST_BE_ENCRYPTED) to text("e2e.files_unencrypted_refused"),
        )
        for ((kind, said) in cases) {
            for (send in listOf(SendAvailability.Allowed, SendAvailability.EncryptionRequired(EncryptionBlock.LOCKED), null)) {
                val line = UploadStrip.lines(
                    listOf(UploadRow("u1", "a.pdf", 3u, 0u, UploadState.Failed(ErrorInfo(kind, null)))),
                    send,
                    10L,
                ).single()
                assertEquals("$kind $send", FileProblem.Said(said), line.failed)
            }
            assertResolvable(said)
        }
    }

    @Test
    fun aCommandInAnEncryptedRoomIsRefusedWithItsTextKept() = runBlocking<Unit> {
        assertEquals(text("mobile.e2e.slash_unavailable"), SendText.commandFailure(FfiException.EncryptionRequired(), SendAvailability.Allowed))
        assertEquals(text("mobile.e2e.slash_unavailable"), SendText.commandFailure(FfiException.EncryptionRequired(), null))
        // A header that refuses sending says its own block.
        assertEquals(
            text("e2e.composer_locked"),
            SendText.commandFailure(FfiException.EncryptionRequired(), SendAvailability.EncryptionRequired(EncryptionBlock.LOCKED)),
        )
        assertResolvable(text("mobile.e2e.slash_unavailable"))
        val s = opened()
        val c = Composer()
        room.sendAnswer = { throw FfiException.Refused(Refusal.COMMAND_NOT_SENT) }
        room.commandAnswer = { throw FfiException.EncryptionRequired() }
        c.type("/topic quillmarsh")
        s.send(c, SendAvailability.Allowed)
        val after = c.state.await("refused") { !it.sending && it.error != null }
        assertEquals("/topic quillmarsh", after.text)
        assertEquals(text("mobile.e2e.slash_unavailable"), after.error)
        s.close()
    }

    @Test
    fun eachNewRefusalOfASendKeepsTheTypedText() = runBlocking<Unit> {
        val s = opened()
        for ((refusal, key) in newRefusals) {
            val c = Composer()
            room.sendAnswer = { throw FfiException.Refused(refusal) }
            c.type("hedgewick $refusal")
            s.send(c, SendAvailability.Allowed)
            val after = c.state.await("refused $refusal") { !it.sending && it.error != null }
            assertEquals("hedgewick $refusal", after.text)
            assertEquals(text(key), after.error)
            assertResolvable(text(key))
        }
        assertTrue(posted.isEmpty())
        s.close()
    }

    @Test
    fun eachNewRefusalOfAnEditKeepsTheEditAndItsText() = runBlocking<Unit> {
        val composer = restedComposer()
        val a = MessageActions(scope, appScope, { room }, composer, { posted += it }, {}, { SendAvailability.Allowed }, clock = AtomicLong(1_000)::get)
        a.beginEdit("m")
        composer.state.await("editing") { it.editing != null }
        for ((refusal, key) in newRefusals) {
            room.editAnswer = { _, _ -> throw FfiException.Refused(refusal) }
            composer.type("sloeberry $refusal")
            a.save()
            val after = composer.state.await("refused $refusal") { it.editing?.saving == false && it.error == text(key) }
            assertEquals("sloeberry $refusal", after.text)
            assertNotNull(after.editing)
        }
    }

    @Test
    fun aFailedEncryptedRowSaysEncryptionIsNotReady() {
        val failed = Delivery.Failed(ErrorInfo(ErrorKind.EncryptionRequired, null))
        assertEquals(listOf(text("room_timeline.not_sent"), text("e2e.composer_unavailable")), RowTexts.failed(failed, SendAvailability.Allowed))
        // Where the header refuses sending, its block.
        assertEquals(
            listOf(text("room_timeline.not_sent"), text("e2e.composer_waiting")),
            RowTexts.failed(failed, SendAvailability.EncryptionRequired(EncryptionBlock.WAITING_KEYS)),
        )
        // Its retry refused the same way says the same.
        assertEquals(text("e2e.composer_unavailable"), SendText.failure(FfiException.EncryptionRequired(), SendAvailability.Allowed))
    }

    /**
     * The draft of an encrypted room is kept as a plain room's: in the core's memory and in the
     * activity's saved state (a `Bundle` the system holds for a process restart), never written
     * to disk by the app: no persistable state, no task persisted across reboots, no file or
     * preference holds it.
     */
    @Test
    fun theDraftIsNeverWrittenToDisk() {
        fun source(path: String): String {
            val file = listOf(java.io.File(path), java.io.File("app/$path")).firstOrNull { it.isFile } ?: error("$path not found")
            return file.readText()
        }
        val main = "src/main/kotlin/io/github/sokolcloud/rustket/"
        val activity = SourceGuard.stripComments(source("${main}MainActivity.kt"))
        assertTrue(activity.contains("outState.putString(KEY_DRAFT, DraftRules.forSavedState(nav.room?.let(core::draft)))"))
        // With whose it is: another user never sees it.
        assertTrue(activity.contains("outState.putString(KEY_DRAFT_USER, nav.user)"))
        assertTrue(activity.contains("val mine = nav.room != null && core.restoresDrafts(nav.room.serverId, nav.user)"))
        assertTrue(activity.contains("user = state.getString(KEY_DRAFT_USER),"))
        val core = SourceGuard.stripComments(source("${main}app/AppCore.kt"))
        assertTrue(core.contains(".let { it.copy(user = it.owned?.let(::draftsOwner), formUser = it.create?.serverId?.let(::draftsOwner)) }"))
        assertTrue(activity.contains("if (nav.room != null && mine) {") && activity.contains("nav.thread?.takeIf { mine }?.let"))
        assertTrue(activity.contains("outState.putBoolean(KEY_DRAFT_TOLD, nav.room?.let(core::draftTold) == true)"))
        assertTrue(activity.contains("outState.putBoolean(KEY_THREAD_DRAFT_TOLD, nav.thread?.let(core::threadDraftTold) == true)"))
        for (banned in listOf("PersistableBundle", "outPersistentState", "SharedPreferences", "DataStore", "writeText", "FileOutputStream")) {
            assertFalse("$banned in MainActivity", activity.contains(banned))
        }
        assertFalse(source("src/main/AndroidManifest.xml").contains("persistableMode"))
        val composer = SourceGuard.stripComments(source("${main}app/Composer.kt"))
        for (banned in listOf("SharedPreferences", "DataStore", "writeText", "FileOutputStream", "Log.", "println(")) {
            assertFalse("$banned in the composer", composer.contains(banned))
        }
    }

    private fun encrypted(send: SendAvailability, sending: SendEncryption = SendEncryption.OFF) =
        header(send = send).copy(encryption = RoomEncryption(true, RoomKeyState.READY, null, sending))

    private val loading = SendAvailability.EncryptionRequired(EncryptionBlock.KEYS_LOADING)

    /** A return to the app: typing goes on while the keys load, nothing goes out, and the first other header ends it. */
    @Test
    fun whatIsTypedWhileTheKeysLoadStaysAndNothingGoesOut() = runBlocking<Unit> {
        val s = opened()
        val c = restedComposer()
        val row = message("m", 1, delivery = Delivery.Failed(ErrorInfo(ErrorKind.Network, null)))
        fun publish(h: RoomHeader) = room.publish(timeline(row).copy(header = h))
        val only = CopyOnWriteArrayList<Boolean>()
        room.goesReadable = { only += it }
        publish(encrypted(SendAvailability.Allowed, SendEncryption.ENCRYPTED))
        c.type("sloe")
        val held = encrypted(loading)
        publish(held)
        s.timeline.await("held") { it?.header?.send == loading }
        var text = "sloe"
        for (letter in "berry") {
            text += letter
            c.type(text)
            assertFalse(s.send(c, held.send, sealed = EncryptionRules.sealed(held)))
        }
        s.retrySend("m")
        assertEquals("sloeberry", c.state.value.text)
        assertNull(c.state.value.error)
        assertTrue(s.retrying.value.isEmpty())
        assertTrue(EncryptionRules.sealed(held))
        // An edit is kept as well.
        val composer = restedComposer()
        var send: SendAvailability = SendAvailability.Allowed
        val a = MessageActions(scope, appScope, { room }, composer, { posted += it }, {}, { send }, clock = AtomicLong(1_000)::get)
        a.beginEdit("m")
        composer.state.await("editing") { it.editing != null }
        composer.type("hedgewick")
        send = loading
        assertFalse(a.save())
        assertEquals(false, composer.state.value.editing?.saving)
        assertEquals("hedgewick", composer.state.value.text)
        assertTrue(room.calls.none { it.startsWith("send:") || it.startsWith("retry:") || it.startsWith("edit:") })

        val ready = encrypted(SendAvailability.Allowed, SendEncryption.ENCRYPTED)
        publish(ready)
        s.timeline.await("ready") { it?.header?.send == SendAvailability.Allowed }
        assertTrue(s.send(c, ready.send, sealed = EncryptionRules.sealed(ready)))
        c.state.await("sent") { !it.sending }
        assertTrue("send:sloeberry" in room.calls)
        s.retrySend("m")
        s.retrying.await("answered") { it.isEmpty() }
        assertEquals(listOf(true, true), only.toList())
        assertTrue(posted.isEmpty())
        s.close()
    }

    /** The line waits its second out, and one that was not waited for never stands. */
    @Test
    fun theLineOverAHeldFieldStandsAfterASecond() = runBlocking<Unit> {
        val waits = Channel<Long>(Channel.UNLIMITED)
        val over = Channel<Unit>()
        val line = HeldLine { waits.send(it); over.receive() }
        val first = launch { line.watch() }
        assertEquals(1_000L, waits.receive())
        assertFalse(line.shown.value)
        // The keys are there sooner.
        first.cancelAndJoin()
        assertFalse(line.shown.value)
        val second = launch { line.watch() }
        assertEquals(1_000L, waits.receive())
        assertFalse(line.shown.value)
        over.send(Unit)
        line.shown.await("the line") { it }
        second.cancelAndJoin()
        assertFalse(line.shown.value)
        assertResolvable(EncryptionRules.blockText(EncryptionBlock.KEYS_LOADING))
    }

    /** Tapped under the closed lock, back in front of what was typed since when it would go out readable. */
    @Test
    fun aTextTappedAsEncryptedComesBackBeforeItGoesOutReadable() = runBlocking<Unit> {
        val s = opened()
        val less = text("mobile.composer.less_secret")
        assertResolvable(less)
        val c = Composer()
        room.publish(timeline().copy(header = encrypted(SendAvailability.Allowed, SendEncryption.ENCRYPTED)))
        val answer = CountDownLatch(1)
        room.goesReadable = { only ->
            assertTrue(answer.await(30, TimeUnit.SECONDS))
            if (only) throw FfiException.Refused(Refusal.ENCRYPTION_CHANGED)
        }
        c.type("sloeberry")
        assertTrue(s.send(c, SendAvailability.Allowed, sealed = true))
        c.type("typed since")
        answer.countDown()
        val after = c.state.await("back") { it.error != null }
        assertEquals("sloeberry\ntyped since", after.text)
        assertEquals(less, after.error)
        // Without the lock at the tap the refusal keeps its own words.
        val refused = FfiException.Refused(Refusal.ENCRYPTION_CHANGED)
        assertEquals(text("mobile.refusal.encryption_changed"), SendText.retryRefused(refused, null))
        assertEquals(less, SendText.retryRefused(refused, null, sealed = true))
        s.close()
    }

    /** A command goes out readable: one typed under the closed lock is not run, also when the room is not encrypted any more. */
    @Test
    fun aCommandTappedAsEncryptedIsNotRun() = runBlocking<Unit> {
        val s = opened()
        room.sendAnswer = { throw FfiException.Refused(Refusal.COMMAND_NOT_SENT) }
        val cases = listOf(
            encrypted(SendAvailability.Allowed, SendEncryption.ENCRYPTED) to "mobile.e2e.slash_unavailable",
            encrypted(loading) to "mobile.e2e.slash_unavailable",
            encrypted(SendAvailability.EncryptionRequired(EncryptionBlock.LOCKED)) to "e2e.composer_locked",
            encrypted(SendAvailability.AskUnencrypted(UnencryptedReason.ROOM_OFF, false)) to "mobile.e2e.answer_first",
            encrypted(SendAvailability.Allowed, SendEncryption.AGREED) to "mobile.composer.less_secret",
        )
        for ((now, key) in cases) {
            room.publish(timeline().copy(header = now))
            val c = Composer()
            c.type("/shrug quillmarsh")
            assertTrue(s.send(c, SendAvailability.Allowed, sealed = true))
            val after = c.state.await(key) { !it.sending }
            assertEquals("/shrug quillmarsh", after.text)
            assertEquals(text(key), after.error)
            assertResolvable(text(key))
        }
        assertTrue(room.calls.none { it.startsWith("command:") })
        s.close()
    }

    @Test
    fun aHeldFieldRestsInItsPlace() {
        val path = "src/main/kotlin/io/github/sokolcloud/rustket/ui/"
        fun code(name: String) = SourceGuard.stripComments(
            listOf(java.io.File(path + name), java.io.File("app/$path$name")).first { it.isFile }.readText(),
        )
        val screen = code("RoomScreen.kt")
        val submit = screen.substringAfter("val submit = {").substringBefore("\n    }")
        assertTrue(submit.substringAfter("when {").trim().startsWith("held -> false"))
        for (part in listOf(
            "if (blocked != null && !held) {",
            "if (suggestions != null && !held) {",
            "SaveButton(editing.saving, state.canSend && !held, ",
            "AttachButton(enabled = AttachRules.takesTap(header.upload, send), onClick = onAttach)",
            "if (held) lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) { heldLine.watch() }",
            "if (held && keysLoad) SendingLine(",
            "session.send(composer, send, drawn, sealed)",
        )) assertTrue(part, part in screen)
        // The field itself stays open.
        assertTrue("readOnly = fieldReadOnly(saving)," in screen)
        assertTrue("enabled = row.id !in retrying && !EncryptionRules.held(send)," in code("MessageRow.kt"))
        assertTrue("}, enabled = !rests, modifier = said) {" in code("SendFiles.kt"))
    }

    @Test
    fun theComposerSendsWhatTheHeaderSaysAndShowsTheMark() {
        val path = "src/main/kotlin/io/github/sokolcloud/rustket/ui/RoomScreen.kt"
        val file = listOf(java.io.File(path), java.io.File("app/$path")).firstOrNull { it.isFile } ?: error("$path not found")
        val code = SourceGuard.stripComments(file.readText())
        assertTrue(code.contains("val send = header.send\n"))
        assertTrue(code.contains("val mark = EncryptionRules.sendingMark(header.encryption.sending, editing = editing != null, held = held)"))
        assertTrue(code.contains("if (mark != null && !mark.encrypted) SendingLine(tr(mark.text))"))
        assertTrue(code.contains("leadingIcon = mark?.takeIf { it.encrypted }?.let { m -> { SendingLock(tr(m.text)) } },"))
        assertTrue(code.contains("if (AttachRules.shown(header.upload, send, editing = editing != null)) {"))
        assertTrue(code.contains("IconButton(onClick = { if (submit()) pressed = true }, enabled = state.canSend && !held) {"))
    }
}
