package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.CutUpload
import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.SendAvailability
import io.github.sokolcloud.rustket.ffi.UploadAvailability
import io.github.sokolcloud.rustket.ffi.UploadRow
import io.github.sokolcloud.rustket.ffi.UploadState
import java.io.ByteArrayInputStream
import java.io.File
import java.io.IOException
import java.io.InputStream
import java.nio.file.Files
import java.util.concurrent.CopyOnWriteArrayList
import kotlin.coroutines.cancellation.CancellationException
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test

/** Staging a picked item, the staged copies of uploads, the uploads strip, the attach button. */
class UploadsTest {
    private val root: File = Files.createTempDirectory("outgoing").toFile()

    @After
    fun clean() {
        root.deleteRecursively()
    }

    private val ext: (String) -> String? = { mapOf("image/jpeg" to "jpg", "application/pdf" to "pdf", "video/mp4" to "mp4", "x/y" to "../x")[it] }

    private fun item(name: String?, type: String?, size: Long?, bytes: () -> InputStream) = object : PickedItem {
        override fun describe() = PickedMeta(name, type, size)

        override fun open(): InputStream = bytes()
    }

    /** Everything under [root], as paths relative to it. */
    private fun tree(): List<String> = root.walkTopDown().filter { it != root }.map { it.relativeTo(root).path }.sorted().toList()

    @Test
    fun filesCutOffAreOneSentence() {
        fun file(room: String?, name: String? = null) = CutUpload("rid", null, room, name)
        assertNull(UploadTexts.cut(emptyList()))
        assertEquals(text("mobile.uploads.cut_file", "file" to "a.pdf", "room" to "general"), UploadTexts.cut(listOf(file("general", "a.pdf"))))
        // No name of the file (an encrypted room's), none of the room (gone since).
        assertEquals(text("mobile.uploads.cut", "count" to 1, "rooms" to "secret"), UploadTexts.cut(listOf(file("secret"))))
        assertEquals(text("mobile.uploads.cut_unknown", "count" to 1), UploadTexts.cut(listOf(file(null, "a.pdf"))))
        assertEquals(
            text("mobile.uploads.cut", "count" to 6, "rooms" to "a, b, c, …"),
            UploadTexts.cut(listOf("a", "b", "a", "c", null, "d").map { file(it, "x") }),
        )
        for (files in listOf(listOf(file("general", "a.pdf")), listOf(file("a"), file("b")), listOf(file(null)))) assertResolvable(UploadTexts.cut(files)!!)
    }

    @Test
    fun aNameIsTheLastPartWithoutControlOrDirectionCharactersAndFitsTheLimit() {
        assertEquals("photo.jpg", Staging.name("photo.jpg", "image/jpeg", ext))
        assertEquals("passwd", Staging.name("../../etc/passwd", null, ext))
        assertEquals("evil.exe", Staging.name("C:\\dir\\evil.exe", null, ext))
        assertEquals("ab.txt", Staging.name("a\u0000b\u202E.txt", null, ext))
        assertEquals("ab.txt", Staging.name("  a\nb.txt  ", null, ext))
        // Nothing left, or only dots: a name from the type.
        assertEquals("image.jpg", Staging.name("..", "image/jpeg", ext))
        assertEquals("image.jpg", Staging.name("dir/", "image/jpeg", ext))
        assertEquals("file.pdf", Staging.name(null, "application/pdf", ext))
        assertEquals("video.mp4", Staging.name("", "video/mp4", ext))
        assertEquals("file", Staging.name(null, null, ext))
        // An extension the type table gives that is not one stays out.
        assertEquals("file", Staging.name(null, "x/y", ext))
        // 300 characters: cut to the byte limit with the extension kept.
        val long = "a".repeat(300) + ".pdf"
        val cut = Staging.name(long, null, ext)
        assertTrue(cut.endsWith(".pdf"))
        assertEquals(Staging.MAX_NAME_BYTES, cut.toByteArray().size)
        // Never between a surrogate pair, counted in UTF-8 bytes.
        val emoji = Staging.name("\uD83D\uDE00".repeat(100) + ".png", null, ext)
        assertTrue(emoji.toByteArray().size <= Staging.MAX_NAME_BYTES)
        assertTrue(emoji.endsWith(".png"))
        assertFalse(emoji.removeSuffix(".png").last().isHighSurrogate())
        // A long last part without an extension.
        assertEquals(Staging.MAX_NAME_BYTES, Staging.name("b".repeat(300), null, ext).toByteArray().size)
    }

    @Test
    fun aTypeIsPassedOnOnlyWellFormedAndNeverAsOctetStream() {
        assertEquals("image/jpeg", Staging.mime("image/jpeg"))
        assertEquals("image/png", Staging.mime(" IMAGE/PNG; q=1"))
        assertNull(Staging.mime(null))
        assertNull(Staging.mime("application/octet-stream"))
        assertNull(Staging.mime("text"))
        assertNull(Staging.mime("image/png\nX-Evil: 1"))
        assertNull(Staging.mime("../../x/y"))
        assertNull(Staging.mime("a/" + "b".repeat(200)))
        assertEquals(SendKind.IMAGE, Staging.kind("image/png"))
        assertEquals(SendKind.VIDEO, Staging.kind("video/mp4"))
        assertEquals(SendKind.AUDIO, Staging.kind("audio/ogg"))
        assertEquals(SendKind.OTHER, Staging.kind(null))
        // A small picture only of a raster image, never of an SVG.
        assertTrue(Staging.thumbnail("image/jpeg"))
        assertFalse(Staging.thumbnail("image/svg+xml"))
        assertFalse(Staging.thumbnail("application/pdf"))
        assertFalse(Staging.thumbnail(null))
    }

    /** What an encrypted room's members get of a photo: the sides it is shown with. */
    @Test
    fun aTurnedPhotoSaysItsSidesTheOtherWay() {
        assertEquals(4_000 to 3_000, Staging.sides(4_000, 3_000, 250, 187))
        assertEquals(3_000 to 4_000, Staging.sides(4_000, 3_000, 187, 250))
        assertEquals(4_000 to 3_000, Staging.sides(3_000, 4_000, 250, 187))
        assertEquals(3_000 to 4_000, Staging.sides(3_000, 4_000, 187, 250))
        // Nearly square, and square: nothing to tell a turn by, or nothing to turn.
        assertEquals(1_001 to 1_000, Staging.sides(1_001, 1_000, 250, 250))
        assertEquals(500 to 500, Staging.sides(500, 500, 250, 250))
    }

    @Test
    fun aCopyLandsInADirectoryOfItsOwnWithTheNameAndType() {
        val staged = Staging.stage(root, item("../x/../report.pdf", "application/pdf", 3) { ByteArrayInputStream(byteArrayOf(1, 2, 3)) }, 10, ext) { true }
        assertEquals("report.pdf", staged.name)
        assertEquals("application/pdf", staged.mime)
        assertEquals(3L, staged.size)
        assertEquals(root.canonicalFile, staged.dir.parentFile.canonicalFile)
        assertEquals(listOf(staged.dir.name, staged.dir.name + File.separator + "report.pdf"), tree())
        // Two copies of one name never meet.
        val again = Staging.stage(root, item("report.pdf", null, null) { ByteArrayInputStream(byteArrayOf(9)) }, null, ext) { true }
        assertTrue(again.dir != staged.dir)
        assertNull(again.mime)
    }

    @Test
    fun aSizeKnownToBeOverTheLimitIsRefusedBeforeTheCopy() {
        var opened = false
        try {
            Staging.stage(root, item("a.bin", null, 11) { opened = true; ByteArrayInputStream(ByteArray(1)) }, 10, ext) { true }
            fail("not refused")
        } catch (e: TooLargeException) {
            assertEquals(10L, e.maxBytes)
        }
        assertFalse(opened)
        assertEquals(emptyList<String>(), tree())
        // Exactly the limit is taken.
        Staging.stage(root, item("a.bin", null, 10) { ByteArrayInputStream(ByteArray(10)) }, 10, ext) { true }
    }

    @Test
    fun aSizeThatLiesOrAStreamThatDoesNotEndStopsAtTheLimitAndNothingStays() {
        // The provider says 5 bytes and gives 100.
        try {
            Staging.stage(root, item("a.bin", null, 5) { ByteArrayInputStream(ByteArray(100)) }, 50, ext) { true }
            fail("not refused")
        } catch (e: TooLargeException) {
            assertEquals(50L, e.maxBytes)
        }
        assertEquals(emptyList<String>(), tree())
        // A stream without an end, and no size: stopped one byte past the limit, which nothing passes.
        var read = 0L
        val endless = object : InputStream() {
            override fun read(): Int = 7.also { read++ }

            override fun read(b: ByteArray, off: Int, len: Int): Int {
                b.fill(7, off, off + len)
                read += len
                return len
            }
        }
        try {
            Staging.stage(root, item("b.bin", null, null) { endless }, 1000, ext) { true }
            fail("not refused")
        } catch (e: TooLargeException) {
            assertEquals(1000L, e.maxBytes)
        }
        assertEquals(1001L, read)
        assertEquals(emptyList<String>(), tree())
        // No limit from the server: the hard cap is the limit.
        assertEquals(Staging.HARD_CAP, Staging.limit(null))
        assertEquals(10L, Staging.limit(10))
        assertEquals(Staging.HARD_CAP, Staging.limit(Long.MAX_VALUE))
        assertFalse(Staging.tooLarge(Long.MAX_VALUE, null))
        assertFalse(Staging.tooLarge(null, 10))
    }

    @Test
    fun aFailedOrStoppedCopyLeavesNothingAndClosesTheStream() {
        var closed = 0
        fun failing() = object : InputStream() {
            override fun read(): Int = throw IOException("gone")

            override fun close() {
                closed++
            }
        }
        try {
            Staging.stage(root, item("a.bin", null, null) { failing() }, null, ext) { true }
            fail("not failed")
        } catch (_: IOException) {
        }
        assertEquals(1, closed)
        assertEquals(emptyList<String>(), tree())
        // Stopped (the item removed, the room left).
        try {
            Staging.stage(root, item("a.bin", null, null) { ByteArrayInputStream(ByteArray(10)) }, null, ext) { false }
            fail("not stopped")
        } catch (_: CancellationException) {
        }
        assertEquals(emptyList<String>(), tree())
    }

    @Test
    fun aNameNeverWritesOutsideItsDirectory() {
        val dir = Staging.newDir(root)
        for (bad in listOf("..", ".", "../x", "a/b", "")) {
            try {
                Staging.fileIn(dir, bad)
                fail("taken: $bad")
            } catch (_: IOException) {
            }
        }
        assertEquals(File(dir, "ok.txt"), Staging.fileIn(dir, "ok.txt"))
    }

    @Test
    fun theStartSweepRemovesOnlyOldCopiesThatNoUploadLists() {
        val now = 10 * Staging.DAY_MS
        fun copy(age: Long): File {
            val dir = Staging.newDir(root)
            val f = File(dir, "f").apply { writeText("x") }
            f.setLastModified(now - age)
            dir.setLastModified(now - age)
            return dir
        }
        val old = copy(Staging.DAY_MS + 1000)
        val listed = copy(5 * Staging.DAY_MS)
        val fresh = copy(1000)
        // A directory whose own time is old but whose file is new (a camera writing into it).
        val writing = copy(3 * Staging.DAY_MS).also { File(it, "f").setLastModified(now - 10) }
        val removed = Staging.sweep(root, setOf(listed), now)
        assertEquals(1, removed)
        assertFalse(old.exists())
        assertTrue(listed.exists())
        assertTrue(fresh.exists())
        assertTrue(writing.exists())
        // No directory at all: nothing to do.
        assertEquals(0, Staging.sweep(File(root, "none"), emptySet(), now))
    }

    @Test
    fun aStagedCopyGoesOnlyOnceItsRowHasLeftTheList() {
        val deleted = CopyOnWriteArrayList<File>()
        val staged = StagedFiles { deleted += it }
        val room = UploadPlace("R", null)
        val thread = UploadPlace("R", "T")
        val a = File("a")
        val b = File("b")
        val c = File("c")
        // A list read before the copy was registered (its row not published yet): the copy stays.
        val early = staged.mark()
        staged.sent("u1", room, a)
        staged.sent("u2", thread, b)
        staged.listed(room, early, emptyList())
        assertTrue(staged.holds("u1"))
        // Listed (waiting, running, failed: a retry reads it again).
        staged.listed(room, staged.mark(), listOf("u1"))
        staged.listed(room, staged.mark(), listOf("u1", "u9"))
        assertEquals(emptyList<File>(), deleted)
        // Another place's list says nothing about it.
        staged.listed(thread, staged.mark(), listOf("u2"))
        assertTrue(staged.holds("u1"))
        // Left the list (sent, cancelled, discarded): deleted, once.
        staged.listed(room, staged.mark(), emptyList())
        assertEquals(listOf(a), deleted)
        staged.listed(room, staged.mark(), emptyList())
        assertEquals(listOf(a), deleted)
        // Gone at once, without a list that held it (a short upload, or one sent while no handle listed it).
        staged.sent("u3", room, c)
        staged.listed(room, staged.mark(), listOf("u9"))
        assertEquals(listOf(a, c), deleted)
        assertEquals(setOf(b), staged.dirs())
        // A sign-out: every copy goes.
        staged.dropAll()
        assertEquals(listOf(a, c, b), deleted)
        assertEquals(emptySet<File>(), staged.dirs())
    }

    @Test
    fun theStripDrawsTheListAsTheFacadeSaysIt() {
        val failed = ErrorInfo(ErrorKind.Refused(Refusal.FILE_TOO_LARGE), null)
        val rows = listOf(
            UploadRow("w", "wait.png", 100u, 0u, UploadState.Waiting),
            UploadRow("u", "up.pdf", 200u, 50u, UploadState.Uploading),
            UploadRow("z", "zero.txt", 0u, 0u, UploadState.Uploading),
            UploadRow("f", "big.mov", 300u, 0u, UploadState.Failed(failed)),
            UploadRow("g", "gone.txt", 3u, 0u, UploadState.Failed(ErrorInfo(ErrorKind.InvalidArgument, null))),
            UploadRow("n", "net.txt", 3u, 0u, UploadState.Failed(ErrorInfo(ErrorKind.Network, null))),
        )
        val lines = UploadStrip.lines(rows, SendAvailability.Allowed, 250)
        assertEquals(listOf("w", "u", "z", "f", "g", "n"), lines.map { it.id })
        assertEquals(UploadLine("w", "wait.png", 100, null, waiting = true, failed = null), lines[0])
        assertEquals(0.25f, lines[1].progress)
        assertFalse(lines[1].waiting)
        assertNull(lines[2].progress)
        assertEquals(FileProblem.TooLarge(250), lines[3].failed)
        assertEquals(UploadText.unreadable(), lines[4].failed)
        assertEquals(FileProblem.Said(text("errors.send_network")), lines[5].failed)
        // Without the header's limit: the plain sentence.
        assertEquals(
            FileProblem.Said(text("mobile.refusal.file_too_large")),
            UploadStrip.lines(rows.subList(3, 4), SendAvailability.Allowed, null)[0].failed,
        )
        assertEquals(emptyList<UploadLine>(), UploadStrip.lines(null, null, null))
        // The limit's sentence names it in the user's units.
        assertEquals(text("room_composer.upload.too_large", "max" to "250 B"), FileProblem.TooLarge(250).sentence { "$it B" })
    }

    @Test
    fun aFailedFileThatMayBeThereSaysSo() {
        val lost = UploadState.Failed(ErrorInfo(ErrorKind.Timeout, null))
        val rows = listOf(true, false).map { UploadRow("u", "a.pdf", 3u, 3u, lost, maybeSent = it) }
        val lines = UploadStrip.lines(rows, SendAvailability.Allowed, 10L)
        val maybe = text("room_composer.upload.maybe_there")
        assertEquals(listOf(maybe, null), lines.map { it.maybe })
        assertEquals(lines[1].failed, lines[0].failed)
        assertResolvable(maybe)
    }

    @Test
    fun theAttachButtonShowsOnlyWhereFilesMayBeSentAndNotWhileEditing() {
        assertTrue(AttachRules.shown(UploadAvailability.ALLOWED, SendAvailability.Allowed, editing = false))
        assertFalse(AttachRules.shown(UploadAvailability.ALLOWED, SendAvailability.Allowed, editing = true))
        for (u in listOf(UploadAvailability.OFF, UploadAvailability.OFF_IN_DIRECT_MESSAGES, UploadAvailability.BLOCKED)) {
            assertFalse(u.name, AttachRules.shown(u, SendAvailability.Allowed, editing = false))
        }
        for (s in allSendAvailability.filter { it != SendAvailability.Allowed }) {
            assertFalse(s.toString(), AttachRules.shown(UploadAvailability.ALLOWED, s, editing = false))
        }
    }

    @Test
    fun aRefusalOfTheTextIsToldApartFromOneOfTheFile() {
        assertTrue(UploadText.aboutText(ErrorInfo(ErrorKind.MessageTooLong(10u), null)))
        assertTrue(UploadText.aboutText(ErrorInfo(ErrorKind.Refused(Refusal.COMMAND_NOT_SENT), null)))
        assertFalse(UploadText.aboutText(ErrorInfo(ErrorKind.Refused(Refusal.FILE_EMPTY), null)))
        assertFalse(UploadText.aboutText(ErrorInfo(ErrorKind.Refused(Refusal.UPLOADS_OFF), null)))
        assertEquals(
            FileProblem.Said(text("room_composer.upload.empty")),
            UploadText.of(ErrorInfo(ErrorKind.Refused(Refusal.FILE_EMPTY), null), SendAvailability.Allowed, 10),
        )
    }
}
