package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.RoomEncryption
import io.github.sokolcloud.rustket.ffi.RoomKeyState
import io.github.sokolcloud.rustket.ffi.SendAvailability
import io.github.sokolcloud.rustket.ffi.SendEncryption
import io.github.sokolcloud.rustket.ffi.UnencryptedReason
import io.github.sokolcloud.rustket.ffi.UploadAvailability
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** How a file would go, from the room's header alone, and the lines that say it. */
class FileRouteTest {
    private fun encryption(encrypted: Boolean, filesEncrypted: Boolean, sending: SendEncryption = SendEncryption.OFF) =
        RoomEncryption(
            encrypted,
            if (encrypted) RoomKeyState.READY else RoomKeyState.OFF,
            null,
            sending,
            filesEncrypted = filesEncrypted,
        )

    @Test
    fun everyCombinationOfTheHeaderGivesItsRoute() {
        for (upload in UploadAvailability.entries) {
            for (encrypted in listOf(false, true)) {
                for (files in listOf(false, true)) {
                    for (sending in SendEncryption.entries) {
                        val expected = when (upload) {
                            UploadAvailability.OFF, UploadAvailability.OFF_IN_DIRECT_MESSAGES ->
                                FileRoute.Refused(text("room_composer.upload.disabled"))
                            UploadAvailability.BLOCKED -> FileRoute.Refused(text("room_composer.block.read_only"))
                            UploadAvailability.ENCRYPTED -> FileRoute.Refused(text("e2e.files_unencrypted_refused"))
                            UploadAvailability.ALLOWED -> when {
                                files -> FileRoute.Encrypted
                                encrypted || sending == SendEncryption.AGREED || sending == SendEncryption.NOT_ENCRYPTED ->
                                    FileRoute.PlainInEncryptedRoom
                                else -> FileRoute.Plain
                            }
                        }
                        val got = FileRoute.of(upload, SendAvailability.ReadOnly, encryption(encrypted, files, sending))
                        assertEquals("$upload encrypted=$encrypted files=$files sending=$sending", expected, got)
                    }
                }
            }
        }
    }

    @Test
    fun textsGoingEncryptedDoNotMakeAFileEncrypted() {
        // The server keeps files unencrypted while texts are encrypted: the file goes plain, and says so.
        val route = FileRoute.of(UploadAvailability.ALLOWED, SendAvailability.Allowed, encryption(true, false, SendEncryption.ENCRYPTED))
        assertEquals(FileRoute.PlainInEncryptedRoom, route)
        assertEquals(text("mobile.e2e.files_unencrypted"), FileRoute.warning(route))
    }

    @Test
    fun aBlockedUploadSaysTheComposersReason() {
        for (send in allSendAvailability.filter { it != SendAvailability.Allowed }) {
            assertEquals(
                "$send",
                FileRoute.Refused(SendText.blocked(send)!!),
                FileRoute.of(UploadAvailability.BLOCKED, send, encryption(false, false)),
            )
        }
        assertEquals(
            FileRoute.Refused(text("mobile.refusal.room_not_writable")),
            FileRoute.of(UploadAvailability.BLOCKED, SendAvailability.Allowed, encryption(false, false)),
        )
    }

    @Test
    fun onlyAPlainFileOfAnEncryptedRoomIsWarnedAbout() {
        val warning = text("mobile.e2e.files_unencrypted")
        assertEquals(warning, FileRoute.warning(FileRoute.PlainInEncryptedRoom))
        assertNull(FileRoute.warning(FileRoute.Plain))
        assertNull(FileRoute.warning(FileRoute.Encrypted))
        assertNull(FileRoute.warning(FileRoute.Refused(text("e2e.files_unencrypted_refused"))))
        assertNull(FileRoute.warning(null))
        assertResolvable(warning)
    }

    /** Where Send says yes to something it is armed for just that; a file that goes readable without a question needs it too. */
    @Test
    fun sendAgreesToTheQuestionOrToAReadableFile() {
        for (route in listOf(FileRoute.Plain, FileRoute.Encrypted, FileRoute.Refused(text("e2e.files_unencrypted_refused")), null)) {
            assertNull("$route", FileRoute.agreedBySend(route, null))
        }
        val readable = FileRoute.agreedBySend(FileRoute.PlainInEncryptedRoom, null)
        val answers = UnencryptedReason.entries.map { FileRoute.agreedBySend(FileRoute.PlainInEncryptedRoom, it) }
        assertEquals("each is another thing to agree to", 1 + answers.size, (answers + readable).filterNotNull().toSet().size)
    }

    /** The yes to a switched-off encryption does not outlive it, whether this button gives it or gave it before: no flag on the files. */
    @Test
    fun onlyAFileOfAnEncryptedRoomIsSentAsReadable() {
        assertEquals(listOf(SendEncryption.AGREED), SendEncryption.entries.filterNot { FileRoute.readableBySend(null, it) })
        for (sending in SendEncryption.entries) {
            assertEquals(listOf(UnencryptedReason.NO_KEY), UnencryptedReason.entries.filter { FileRoute.readableBySend(it, sending) })
        }
    }

    @Test
    fun eachFileASendMayStillSendIsWarnedAlsoUnderARefusal() {
        val copy = StagedCopy(java.io.File("outgoing/x/a.pdf"), "a.pdf", null, 3)
        val warning = text("mobile.e2e.files_unencrypted")
        val plain = FileRoute.PlainInEncryptedRoom
        // Refused once (not connected), still sent by the next Send: warned under its problem.
        val refused = SheetItem(1, name = "a.pdf", copy = copy, copying = false, problem = FileProblem.Said(text("room_timeline.not_sent")))
        assertEquals(warning, FileRoute.lineWarning(plain, refused))
        // Too large before any copy: never sent, no warning.
        val tooLarge = SheetItem(2, name = "b.pdf", copy = null, copying = false, problem = FileProblem.TooLarge(10))
        assertNull(FileRoute.lineWarning(plain, tooLarge))
        // Being copied: it will be sent.
        val copying = SheetItem(3)
        assertEquals(warning, FileRoute.lineWarning(plain, copying))
        val ready = SheetItem(4, name = "c.pdf", copy = copy, copying = false)
        assertEquals(warning, FileRoute.lineWarning(plain, ready))
        for (route in listOf(FileRoute.Plain, FileRoute.Encrypted, FileRoute.Refused(text("e2e.files_unencrypted_refused")), null)) {
            for (item in listOf(refused, tooLarge, copying, ready)) assertNull("$route $item", FileRoute.lineWarning(route, item))
        }
    }

    @Test
    fun theSendSheetSaysARefusalOnlyWhenTheRoomTakesNoFile() {
        val refused = text("e2e.files_unencrypted_refused")
        assertEquals(refused, FileRoute.sheetRefusal(FileRoute.Refused(refused)))
        for (route in listOf(FileRoute.Plain, FileRoute.Encrypted, FileRoute.PlainInEncryptedRoom, null)) {
            assertNull("$route", FileRoute.sheetRefusal(route))
        }
        assertResolvable(refused)
        assertResolvable(text("room_composer.upload.disabled"))
    }

    private fun ui(name: String): String {
        val path = "src/main/kotlin/io/github/sokolcloud/rustket/ui/$name"
        val file = listOf(java.io.File(path), java.io.File("app/$path")).firstOrNull { it.isFile } ?: error("$path not found")
        return SourceGuard.stripComments(file.readText())
    }

    /** The code of the top-level function that starts with [start] (up to the next line that closes it). */
    private fun function(code: String, start: String): String {
        val at = code.indexOf(start)
        assertTrue("$start not found", at >= 0)
        return code.substring(at, code.indexOf("\n}\n", at))
    }

    /** No JVM test draws the sheets: a guard that they are wired to the header's route. */
    @Test
    fun theSheetsShowTheHeadersRoute() {
        val room = ui("RoomScreen.kt")
        assertTrue(room.contains("val fileRoute = snapshot?.header?.let(FileRoute::of)"))
        assertTrue(room.contains("AttachSheet(attach, FileRoute.warning(fileRoute))"))
        assertTrue(room.contains("SendFilesSheet(session, fileRoute, snapshot?.header?.send?.let(EncryptionRules::question), snapshot?.header?.encryption?.sending, core.clock)"))
        val files = ui("SendFiles.kt")
        val attach = function(files, "fun AttachSheet(attach: Attach, warning: LocalizedText?, onDismiss: () -> Unit) {")
        assertTrue(attach.contains("if (warning != null) {"))
        assertTrue(attach.contains("tr(warning),"))
        val sheet = function(files, "fun SendFilesSheet(session: RoomSession, route: FileRoute?, question: EncryptionQuestion?, encryption: SendEncryption?, clock: () -> Long) {")
        assertTrue(sheet.contains("if (question != null) QuestionText(question) else FileRoute.sheetRefusal(route)?.let { ErrorLine(tr(it)) }"))
        assertTrue(sheet.contains("SheetLine(item, route, enabled = !state.sending)"))
        val line = function(files, "private fun SheetLine(item: SheetItem, route: FileRoute?, enabled: Boolean, onRemove: () -> Unit) {")
        assertTrue(line.contains("FileRoute.lineWarning(route, item)?.let {"))
        assertTrue(line.contains("Text(tr(it), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error)"))
    }

    /** The lock of a received encrypted file is drawn in the timeline's picture and file lines and in the file list's row. */
    @Test
    fun theLockIsDrawnWhereTheFacadeSaysSo() {
        val attachments = ui("Attachments.kt")
        val picture = function(attachments, "private fun PictureView(p: Shown.Picture, cx: AttachmentContext) {")
        assertTrue(picture.contains("val mark = AttachmentRules.encryptedMark(p)"))
        assertTrue(picture.contains("if (p.name != null || p.size != null || mark != null) {"))
        assertTrue(picture.contains("mark?.let { EncryptedMark(tr(it)) }"))
        val lines = function(attachments, "internal fun FileLines(")
        assertTrue(lines.contains("AttachmentRules.encryptedMark(f)?.let { EncryptedMark(tr(it)) }"))
        val details = ui("RoomDetails.kt")
        val row = function(details, "private fun FileListRow(")
        assertTrue(row.contains("FilesRules.encryptedMark(row)?.let { EncryptedMark(tr(it)) }"))
        assertTrue(row.contains("val opens = FilesRules.opens(row)"))
        assertTrue(row.contains("enabled = opens,"))
        assertTrue(row.contains("expanded = menu && opens,"))
    }
}
