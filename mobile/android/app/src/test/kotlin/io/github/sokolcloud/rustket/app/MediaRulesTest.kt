package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.AccountPhase
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import kotlinx.coroutines.launch
import org.junit.Test

/** What a tap on each attachment does, the type handed to another app, the viewer's decode rules, its zoom and its screen. */
class MediaRulesTest {
    private val running = DownloadState.Running(1, 10)
    private val done = DownloadState.Done(LocalFile("/c/f", "application/pdf", 10))
    private val failed = DownloadState.Failed(text("app.error"))

    @Test
    fun aTapOnAFileCardInEachState() {
        for (kind in FileKind.entries) {
            for (state in listOf(DownloadState.Idle, running, done, failed)) {
                assertEquals(CardTap.NONE, TapRules.card(kind, null, state, fileThere = true))
            }
        }
        // A file: download, cancel, open; a removed file is downloaded again; a failed one tried again.
        assertEquals(CardTap.DOWNLOAD, TapRules.card(FileKind.OTHER, "u", DownloadState.Idle, false))
        assertEquals(CardTap.CANCEL, TapRules.card(FileKind.OTHER, "u", running, false))
        assertEquals(CardTap.OPEN_FILE, TapRules.card(FileKind.OTHER, "u", done, true))
        assertEquals(CardTap.DOWNLOAD, TapRules.card(FileKind.OTHER, "u", done, false))
        assertEquals(CardTap.DOWNLOAD, TapRules.card(FileKind.OTHER, "u", failed, false))
        // A video opens its screen once here.
        assertEquals(CardTap.DOWNLOAD, TapRules.card(FileKind.VIDEO, "u", DownloadState.Idle, false))
        assertEquals(CardTap.CANCEL, TapRules.card(FileKind.VIDEO, "u", running, false))
        assertEquals(CardTap.OPEN_VIDEO, TapRules.card(FileKind.VIDEO, "u", done, true))
        // A sound is the player's in every state (it downloads first).
        for (state in listOf(DownloadState.Idle, running, done, failed)) {
            assertEquals(CardTap.AUDIO, TapRules.card(FileKind.AUDIO, "u", state, true))
        }
    }

    @Test
    fun whatATapOnAFileCardDoesInWords() {
        val open = "room_render.open_file"
        val play = "room_render.play"
        val cancel = "mobile.files.cancel_download"
        val stop = "mobile.audio.stop_loading"
        fun label(kind: FileKind, state: DownloadState, there: Boolean, phase: AudioPhase? = null, url: String? = "u"): String? =
            TapRules.label(kind, state, TapRules.card(kind, url, state, there), phase)?.also(::assertResolvable)?.key
        val sounds = mapOf(
            null to play,
            AudioPhase.Downloading to stop,
            AudioPhase.Preparing to stop,
            AudioPhase.Playing to "mobile.audio.pause",
            AudioPhase.Paused to play,
            AudioPhase.Failed(text("app.error"), retry = true) to play,
            // It cannot be played here: a tap does nothing.
            AudioPhase.Failed(text("app.error"), retry = false) to null,
        )
        for (state in listOf(DownloadState.Idle, done, failed)) {
            assertEquals(open, label(FileKind.OTHER, state, there = true))
            assertEquals(open, label(FileKind.OTHER, state, there = false))
            assertEquals(play, label(FileKind.VIDEO, state, there = true))
            assertEquals(play, label(FileKind.VIDEO, state, there = false))
            for ((phase, says) in sounds) assertEquals("$phase", says, label(FileKind.AUDIO, state, there = false, phase))
        }
        // A running download is what a tap stops, whatever waits for it.
        for (kind in FileKind.entries) assertEquals(cancel, label(kind, running, there = false))
        for (phase in sounds.keys) assertEquals(cancel, label(FileKind.AUDIO, running, there = false, phase))
        for (kind in FileKind.entries) assertNull(label(kind, DownloadState.Idle, there = false, url = null))
    }

    @Test
    fun aTapOnAPicture() {
        assertEquals(PictureTap.VIEWER, TapRules.picture(PictureShown.BITMAP, hasOriginal = true))
        assertEquals(PictureTap.VIEWER, TapRules.picture(PictureShown.LOADING, hasOriginal = true))
        // As before: a failed one is tried again.
        assertEquals(PictureTap.RETRY, TapRules.picture(PictureShown.FAILED, hasOriginal = true))
        assertEquals(PictureTap.NONE, TapRules.picture(PictureShown.BITMAP, hasOriginal = false))
    }

    @Test
    fun aPictureShownAsAFileActsAsAFileCard() {
        // An SVG or an unknown type in the picture's place: the file card's tap, with or without an original.
        assertEquals(PictureTap.FILE, TapRules.picture(PictureShown.FILE, hasOriginal = true))
        assertEquals(PictureTap.FILE, TapRules.picture(PictureShown.FILE, hasOriginal = false))
        // Which is: download and open with another app, cancel while it downloads, open once here.
        assertEquals(CardTap.DOWNLOAD, TapRules.card(FileKind.OTHER, "u", DownloadState.Idle, false))
        assertEquals(CardTap.CANCEL, TapRules.card(FileKind.OTHER, "u", running, false))
        assertEquals(CardTap.OPEN_FILE, TapRules.card(FileKind.OTHER, "u", done, true))
        // Its menu is the file card's: Save to phone, Share, Open with.
        assertEquals(listOf(FileAction.SAVE, FileAction.SHARE, FileAction.OPEN_WITH), FileMenu.actions)
    }

    @Test
    fun theViewerCapsOnlyTheDownloadItDecodes() {
        assertEquals(ViewerRules.MAX_BYTES, ViewerRules.cap(null))
        for (action in FileAction.entries) assertNull("$action", ViewerRules.cap(action))
    }

    /** A decoder whose steps answer or throw as set. */
    private class FakeDecoder(
        val there: Boolean = true,
        val bounds: () -> Pair<Int, Int>? = { 800 to 600 },
        val header: PictureHeader? = null,
        val decode: (ViewerDecode.Decode) -> String? = { "picture/${it.sample}" },
    ) : ViewerDecoder<String> {
        override fun exists() = there

        override fun header() = header

        override suspend fun decode(plan: (width: Int, height: Int) -> ViewerDecode.Decode?) =
            bounds()?.let { (w, h) -> plan(w, h) }?.let { decode.invoke(it) }
    }

    private fun viewer(type: String?, d: FakeDecoder) = kotlinx.coroutines.runBlocking { ViewerRules.decode(type, d, "file", "gone") }

    @Test
    fun aDecodeThatRunsOutOfMemoryIsTheFileNotTheEndOfTheProcess() {
        assertEquals("picture/1", viewer("image/png", FakeDecoder()))
        assertEquals("picture/2", viewer("image/png", FakeDecoder(bounds = { 8000 to 10 })))
        // Out of memory in the decode or in reading the header: the file's actions.
        assertEquals("file", viewer("image/png", FakeDecoder(decode = { throw OutOfMemoryError("pixels") })))
        assertEquals("file", viewer("image/gif", FakeDecoder(bounds = { throw OutOfMemoryError() })))
        // Not decodable, unreadable, too large, refused by its type: the file.
        assertEquals("file", viewer("image/png", FakeDecoder(decode = { null })))
        assertEquals("file", viewer("image/png", FakeDecoder(decode = { throw java.io.IOException("broken") })))
        assertEquals("file", viewer("image/png", FakeDecoder(bounds = { null })))
        assertEquals("file", viewer("image/png", FakeDecoder(bounds = { 20_001 to 20_000 })))
        // Its bytes say what a decode holds, not its type: a PNG in passes over 100 million pixels.
        val passes = PictureHeader.read(PictureBytes.of(byteArrayOf(0x89.toByte(), 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A) + ByteArray(17) + byteArrayOf(6, 0, 0, 1)))
        assertEquals("file", viewer("image/png", FakeDecoder(bounds = { 10_000 to 10_000 }, header = passes)))
        assertEquals("picture/4", viewer("image/png", FakeDecoder(bounds = { 10_000 to 10_000 })))
        // What must not be opened is not asked for its size either.
        val raw = PictureHeader.read(PictureBytes.of(byteArrayOf(0x49, 0x49, 0x2A, 0) + ByteArray(50)))
        assertEquals("file", viewer("image/png", FakeDecoder(bounds = { throw AssertionError("opened") }, header = raw)))
        assertEquals("file", viewer("image/svg+xml", FakeDecoder(decode = { throw AssertionError("an SVG decoded") })))
        // A file that went: its own answer, also when it goes between the steps.
        assertEquals("gone", viewer("image/png", FakeDecoder(there = false)))
        assertEquals("gone", viewer("image/png", FakeDecoder(decode = { throw java.io.FileNotFoundException() })))
    }

    @Test
    fun aDecodeThatEndsAfterItsScreenWasLeftIsFreed() = kotlinx.coroutines.runBlocking<Unit> {
        val freed = java.util.concurrent.CopyOnWriteArrayList<String>()
        // Kept when nobody left.
        assertEquals("kept", Decoding.keepOrFree(kotlinx.coroutines.Dispatchers.Default, { freed += it }) { "kept" })
        assertEquals(emptyList<String>(), freed.toList())
        // Left while it decodes: freed once it ends, not returned.
        val entered = java.util.concurrent.CountDownLatch(1)
        val release = java.util.concurrent.CountDownLatch(1)
        val job = kotlinx.coroutines.CoroutineScope(kotlinx.coroutines.Dispatchers.Default).launch {
            Decoding.keepOrFree(kotlinx.coroutines.Dispatchers.IO, { freed += it }) {
                entered.countDown()
                release.await()
                "late"
            }
            freed += "returned"
        }
        assertTrue(entered.await(10, java.util.concurrent.TimeUnit.SECONDS))
        job.cancel()
        release.countDown()
        job.join()
        assertEquals(listOf("late"), freed.toList())
    }

    /** The viewer's picture over the stops of its screen (`ui/ViewerScreen` starts [ViewedPicture.whileStarted] with each start). */
    @Test
    fun theFullPictureIsGivenBackWhileTheScreenIsStopped() = kotlinx.coroutines.runBlocking<Unit> {
        val seen = ArrayList<String>()
        lateinit var v: ViewedPicture<String>
        v = ViewedPicture({ it.startsWith("full") }, { seen += "$it dropped=${v.dropped}" }, failed = { it.startsWith("failed") })
        var decodes = 0
        var gate: kotlinx.coroutines.CompletableDeferred<Unit>? = null
        var answer = "full"
        suspend fun started(until: () -> Boolean): kotlinx.coroutines.Job {
            val job = launch {
                v.whileStarted {
                    decodes++
                    gate?.await()
                    "$answer$decodes"
                }
            }
            kotlinx.coroutines.withTimeout(10_000) { while (!until()) kotlinx.coroutines.yield() }
            return job
        }
        suspend fun kotlinx.coroutines.Job.stop() {
            cancel()
            join()
        }
        val first = started { v.decoded != null }
        assertEquals("full1", v.decoded)
        assertFalse(v.dropped)
        first.stop()
        // Marked before it is freed (a drawing in between must not touch it), and freed once.
        assertEquals(listOf("full1 dropped=true"), seen)
        // Back: still dropped until the new one is there; what it was stays known (its size, its place).
        gate = kotlinx.coroutines.CompletableDeferred()
        val second = started { decodes == 2 }
        assertTrue(v.dropped)
        assertEquals("full1", v.decoded)
        // Stopped again while it decodes: nothing is freed twice.
        second.stop()
        assertEquals(1, seen.size)
        gate = null
        val third = started { !v.dropped }
        assertEquals("full3", v.decoded)
        third.stop()
        assertEquals(listOf("full1 dropped=true", "full3 dropped=true"), seen)
        // No memory for it just now: it stays what it was, nothing is freed again, and the next start tries again.
        answer = "failed"
        val short = started { decodes == 4 }
        kotlinx.coroutines.yield()
        assertEquals("full3" to true, v.decoded to v.dropped)
        short.stop()
        assertEquals(2, seen.size)
        // The file went meanwhile: that answer stays, and is not asked for again.
        answer = "gone"
        val fourth = started { !v.dropped }
        assertEquals("gone5", v.decoded)
        fourth.stop()
        assertFalse(v.dropped)
        started { true }.let { job ->
            kotlinx.coroutines.yield()
            job.stop()
        }
        assertEquals(5, decodes)
        assertEquals(2, seen.size)
        // A first decode that failed is an answer.
        val other = ViewedPicture<String>({ false }, {}, failed = { true })
        val job = launch { other.whileStarted { "failed" } }
        kotlinx.coroutines.withTimeout(10_000) { while (other.decoded == null) kotlinx.coroutines.yield() }
        assertFalse(other.dropped)
        job.stop()
    }

    /** "Not now" is no answer that stays: what is there stays there, and it is asked for again at a tap or once pictures can be had. */
    @Test
    fun aPictureThatIsPutOffIsAskedForAgain() = kotlinx.coroutines.runBlocking<Unit> {
        val available = kotlinx.coroutines.flow.MutableStateFlow(false)
        val retry = ViewerRetry(available)
        val answers = kotlinx.coroutines.channels.Channel<String>(kotlinx.coroutines.channels.Channel.UNLIMITED)
        val asked = ArrayList<Boolean>()
        val v = ViewedPicture<String>(
            { it.startsWith("full") }, {}, failed = { it == "file" },
            later = { if (it.startsWith("not now")) suspend { retry.wait(now = it == "not now: no process") } else null },
        )
        suspend fun until(condition: () -> Boolean) = kotlinx.coroutines.withTimeout(10_000) { while (!condition()) kotlinx.coroutines.yield() }
        fun start() = launch { v.whileStarted { answers.receive().also { asked += retry.asked; if (it != "not now: no process") retry.ran() } } }
        var job = start()
        answers.send("not now: no process")
        until { v.putOff }
        // The first of all: the thumbnail stands there as before, not "not a picture".
        assertEquals(null to false, v.decoded to v.dropped)
        // The process is there: asked for by itself, and "not now" is gone meanwhile.
        available.value = true
        until { !v.putOff }
        assertNull(v.decoded)
        answers.send("full 1")
        until { v.decoded == "full 1" }
        job.cancel()
        job.join()
        assertTrue(v.dropped)
        // Back from Home, and it is put off over the picture itself: its size and place stay, a process that is there is nothing new.
        job = start()
        answers.send("not now: it rests")
        until { v.putOff }
        repeat(100) { kotlinx.coroutines.yield() }
        assertTrue(v.putOff)
        assertEquals("full 1" to true, v.decoded to v.dropped)
        // Home and back again: asked anew.
        job.cancel()
        job.join()
        assertFalse(v.putOff)
        job = start()
        answers.send("not now: it rests")
        until { v.putOff }
        assertEquals(listOf(false, false, false, false), asked)
        // A tap is one more run, and still stands when there was no process for it.
        available.value = false
        retry.tap()
        until { !v.putOff }
        answers.send("not now: no process")
        until { v.putOff }
        available.value = true
        until { !v.putOff }
        answers.send("not now: it rests")
        until { v.putOff }
        assertEquals(listOf(true, true), asked.takeLast(2))
        assertFalse(retry.asked)
        // The process went and came back.
        available.value = false
        repeat(100) { kotlinx.coroutines.yield() }
        available.value = true
        until { !v.putOff }
        answers.send("full 2")
        until { v.decoded == "full 2" }
        assertEquals(false to false, v.dropped to asked.last())
        job.cancel()
    }

    /** Only what says in its bytes that it moves is played, whatever type it was sent with. */
    @Test
    fun onlyAMovingPictureIsPlayed() {
        fun header(bytes: ByteArray) = PictureHeader.read(PictureBytes.of(bytes))
        fun webp(flags: Int, next: String) = "RIFF".toByteArray() + ByteArray(4) + "WEBPVP8X".toByteArray() + byteArrayOf(10, 0, 0, 0, flags.toByte(), 0, 0, 0, 9, 0, 0, 9, 0, 0) +
            next.toByteArray() + ByteArray(30)
        val gif = header("GIF89a".toByteArray() + ByteArray(20))
        assertTrue(ViewerRules.moves("image/gif", gif))
        assertTrue(ViewerRules.moves("image/webp", header(webp(0x02, "ANIM"))))
        assertFalse("another type", ViewerRules.moves("image/png", gif) || ViewerRules.moves(null, gif))
        assertFalse("no flag", ViewerRules.moves("image/webp", header(webp(0x10, "ANIM"))))
        assertFalse("one picture", ViewerRules.moves("image/webp", header(webp(0x10, "VP8 "))))
        // Only what the platform itself takes for a WebP is played as one.
        val other = "RIFF0000WEBPabcd".toByteArray() + ByteArray(4) + webp(0x02, "ANIM").drop(12)
        assertFalse("another first chunk", ViewerRules.moves("image/webp", header(other)))
        assertFalse(ViewerRules.moves("image/webp", header("RIFF0000WEBPVP8L".toByteArray() + ByteArray(30))))
        val raw = byteArrayOf(0, 0, 0, 24) + "ftypcrx ".toByteArray() + ByteArray(40)
        val png = byteArrayOf(0x89.toByte(), 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A) + ByteArray(40)
        for (type in listOf("image/gif", "image/webp")) for (file in listOf(raw, png, byteArrayOf(-1, -40, -1) + ByteArray(40), ByteArray(0))) {
            assertFalse(ViewerRules.moves(type, header(file)))
        }
    }

    private fun source(path: String): String {
        val p = "src/main/kotlin/io/github/sokolcloud/rustket/$path"
        val file = listOf(java.io.File(p), java.io.File("app/$p")).firstOrNull { it.isFile } ?: error("$p not found")
        return SourceGuard.stripComments(file.readText())
    }

    /** No JVM test draws the viewer: a guard that its bitmap follows the screen's stops, is never drawn after, and keeps its zoom. */
    @Test
    fun theViewersBitmapFollowsTheScreensStops() {
        val viewer = source("ui/ViewerScreen.kt")
        assertTrue(Regex("""repeatOnLifecycle\(Lifecycle\.State\.STARTED\) \{\s+viewed\.whileStarted \{ Decoding\.keepOrFree\(""").containsMatchIn(viewer))
        // One painter for the picture and its return: the zoom is remembered by painter.
        assertTrue(viewer.contains("is Decoded.Still -> remember(viewed) { StillPainter(viewed) { latestThumb } }"))
        assertTrue(viewer.contains("var zoom by remember(painter, media)"))
        // One picture decoded at a time: the next one's file makes a new holder, whose predecessor is stopped and freed.
        assertEquals(1, Regex("""decodeForViewer\(f, """).findAll(viewer).count())
        assertTrue(viewer.contains("val viewed = remember(ref, done, still) {"))
        // What moves plays only while its screen is started, and only the picture on it; left, its frames go.
        assertTrue(viewer.contains("var asStill by remember(ref, done) {"))
        assertTrue(Regex("""LaunchedEffect\(moving, lifecycle\) \{[^}]*repeatOnLifecycle\(Lifecycle\.State\.STARTED\) \{\s+launch \{ painter\.follow\(\) \}\s+withContext\(Dispatchers\.Default\) \{ player\.run\(""").containsMatchIn(viewer))
        assertTrue(viewer.contains("DisposableEffect(moving) { onDispose { moving?.first?.clear() } }"))
        // The next picture's own download from the first look on (DownloadStateTest).
        assertEquals(1, Regex("collectAsStateWithLifecycle").findAll(source("ui/Files.kt").substringAfter("fun downloadState(")).count())
        assertTrue(source("ui/Files.kt").contains("val state = downloadState(flow)"))
        // A touch goes on, and a swipe ends where it began, when the picture arrives under the finger.
        assertEquals(listOf("media", "media"), Regex("""\.pointerInput\(([^)]*)\)""").findAll(viewer.substringAfter("private fun Zoomable(")).map { it.groupValues[1] }.toList())
        assertTrue(Regex("""\} finally \{\s+(?://[^\n]+\s+)?if \(swiping\) onAside\(0f\)""").containsMatchIn(viewer))
        // A file action stays with its picture, and every zoom and move forgets a step that waits.
        assertTrue(viewer.contains("rememberFileActor(core, ref, ViewerRules.cap(FileAction.SAVE), core.viewerFile)"))
        assertTrue(viewer.contains("ServeWaitingFile(core, ref.takeUnless { place.gone })"))
        assertEquals(listOf("zoom = to"), Regex("(?<![\\w.])zoom = [^\n]+").findAll(viewer).map { it.value }.toList())
        assertTrue(viewer.contains("if (to != zoom) latestStay()"))
        // A touch the system took over (its back gesture) turns nothing.
        assertTrue(Regex("""val taken = event\.changes\.any \{ it\.isConsumed \}\s+if \(taken\) break""").containsMatchIn(viewer))
        assertFalse(viewer.contains("systemGestureExclusion"))
        // Read as it draws; the bitmap itself only where it is made and freed.
        assertTrue(viewer.contains("val image = if (viewed.dropped) thumb() else (viewed.decoded as? Decoded.Still)?.image"))
        assertEquals(listOf("d.bitmap.recycle"), Regex("""\bd\.bitmap\.\w+""").findAll(viewer).map { it.value }.toList())
    }

    /** Black screens: no light ground behind the navigation bar, and the activity's look never after theirs. */
    @Test
    fun theBarsOverABlackScreenAreDark() {
        val viewer = source("ui/ViewerScreen.kt")
        assertTrue(Regex("""DisposableEffect\(bars\) \{\s+bars\(true\)\s+onDispose \{ bars\(false\) \}""").containsMatchIn(viewer))
        // From Android 15 on the window's colour is ignored: only the call that owns the ground sets it.
        for (f in listOf("ui/ViewerScreen.kt", "ui/VideoScreen.kt", "MainActivity.kt")) assertFalse(f, source(f).contains("navigationBarColor"))
        for (f in listOf("ui/ViewerScreen.kt", "ui/VideoScreen.kt")) assertTrue(f, source(f).contains("    LightBarIcons()\n"))
        // Effects run in order, a launched one later.
        val activity = source("MainActivity.kt")
        assertTrue(Regex("""DisposableEffect\(dark\) \{\s+applyLook\(dark\)""").containsMatchIn(activity))
        assertEquals(3, Regex("""applyLook\(""").findAll(activity).count())
        assertTrue(Regex("""private fun applyBars\(dark: Boolean\) \{\s+barsDark = dark\s+enableEdgeToEdge\(""").containsMatchIn(activity))
        // Half a turn: the library's hidden view repeats its first call, the app's own, added after it, puts the bars right.
        assertTrue(Regex("""applyLook\([^\n]+\n\s+keepBars\(\)\n""").containsMatchIn(activity))
        assertTrue(activity.contains("override fun onConfigurationChanged(newConfig: Configuration) = applyBars(barsDark)"))
        assertTrue(activity.contains("remember(dark) { { black: Boolean -> applyBars(dark || black) } }"))
        assertTrue(activity.contains("LocalBlackBars provides blackBars"))
    }

    /** The player's surface is made just before a frame is drawn, and Compose lays its view out in one: the next must be asked for. */
    @Test
    fun theVideosViewAsksForTheFrameItsSurfaceNeeds() {
        assertTrue(source("ui/VideoScreen.kt").contains("video.addOnLayoutChangeListener { v, _, _, _, _, _, _, _, _ -> v.postInvalidateOnAnimation() }"))
    }

    @Test
    fun aPausedVideoStaysPausedWhenItsPlayerIsMadeAnew() {
        val screen = source("ui/VideoScreen.kt")
        assertTrue(screen.contains("var plays by rememberSaveable { mutableStateOf(true) }"))
        assertTrue(screen.contains(Regex("""video\.seekTo\(position\)\s+if \(plays\) video\.start\(\)\s+ready = true""")))
        // A player that lost its surface is no pause: what plays goes on after Home.
        assertTrue(screen.contains("if (ready) plays = v.isPlaying"))
        assertTrue(screen.contains(Regex("""override fun surfaceDestroyed\(holder: SurfaceHolder\) \{\s+ready = false""")))
    }

    @Test
    fun onlyAnotherAppsContentAddressIsRead() {
        val own = "io.github.sokolcloud.rustket.files"
        assertTrue(PickedRules.readable("content", "com.android.providers.media.documents", own))
        assertFalse(PickedRules.readable("file", "", own))
        assertFalse(PickedRules.readable("content", null, own))
        assertFalse(PickedRules.readable("content", own, own))
        // A user id before the host still names the app's own provider.
        assertFalse(PickedRules.readable("content", "0@$own", own))
        assertFalse(PickedRules.readable("content", "10@IO.github.sokolcloud.rustket.FILES", own))
        assertFalse(PickedRules.readable("content", "0@$own:80", own))
    }

    @Test
    fun aSaveNeverLeavesAnEmptyOrPartialDocumentWithoutAWord() {
        // Cancelled: no document, nothing to do.
        assertEquals(SaveStep.NONE, SaveRules.answer(target = false, foreign = false, pending = true, fileThere = true))
        assertEquals(SaveStep.NONE, SaveRules.answer(target = false, foreign = false, pending = false, fileThere = false))
        assertEquals(SaveStep.COPY, SaveRules.answer(target = true, foreign = true, pending = true, fileThere = true))
        // The process died while the screen was open, or the download went: the document goes.
        assertEquals(SaveStep.DISCARD, SaveRules.answer(target = true, foreign = true, pending = false, fileThere = false))
        assertEquals(SaveStep.DISCARD, SaveRules.answer(target = true, foreign = true, pending = true, fileThere = false))
        // A copy that failed (halfway too) is not left behind.
        assertEquals(SaveStep.DISCARD, SaveRules.afterCopy(copied = false))
        assertEquals(SaveStep.NONE, SaveRules.afterCopy(copied = true))
    }

    @Test
    fun aFileAddressIsRefused() {
        // Not another app's document: neither written to nor deleted, whatever there is to copy, and the user is told.
        for (pending in listOf(true, false)) for (there in listOf(true, false)) {
            assertEquals(SaveStep.REFUSE, SaveRules.answer(target = true, foreign = false, pending = pending, fileThere = there))
        }
        assertEquals(text("mobile.files.save_failed"), SaveRules.sentence(SaveStep.REFUSE, SaveStep.REFUSE, null))
    }

    @Test
    fun aFileChosenToOverwriteThatNothingWasWrittenIntoIsNotDeleted() {
        // The picker's new, empty document and one the copy opened go.
        assertTrue(SaveRules.deletes(written = false, empty = true))
        assertTrue(SaveRules.deletes(written = true, empty = false))
        // An existing file the user picked, untouched: it stays as it was.
        assertFalse(SaveRules.deletes(written = false, empty = false))
    }

    @Test
    fun anActionWaitsForItsDownload() {
        assertFalse(TapRules.openWhenDone(true, running))
        assertTrue(TapRules.openWhenDone(true, done))
        assertFalse(TapRules.openWhenDone(false, done))
        assertFalse(TapRules.openWhenDone(true, failed))
    }

    @Test
    fun theTypeHandedToAnotherApp() {
        val map = mapOf("pdf" to "application/pdf", "png" to "image/png", "evil" to "text/html; x")
        val byExt: (String) -> String? = { map[it] }
        assertEquals("application/pdf", FileTypes.forOtherApp("application/pdf", "x.png", byExt))
        // The download's type is lower-cased; a missing or generic one gives way to the extension's.
        assertEquals("image/png", FileTypes.forOtherApp("IMAGE/PNG", null, byExt))
        assertEquals("application/pdf", FileTypes.forOtherApp(null, "Report.PDF", byExt))
        assertEquals("image/png", FileTypes.forOtherApp(FileTypes.OCTET, "a.png", byExt))
        // Nothing usable: the generic type; never a malformed one.
        assertEquals(FileTypes.OCTET, FileTypes.forOtherApp(null, "noext", byExt))
        assertEquals(FileTypes.OCTET, FileTypes.forOtherApp(null, "a.evil", byExt))
        assertEquals(FileTypes.OCTET, FileTypes.forOtherApp("text/html\nx", ".hidden", byExt))
        assertEquals(FileTypes.OCTET, FileTypes.forOtherApp("*/*", null, byExt))
        assertEquals(FileTypes.OCTET, FileTypes.forOtherApp(null, null, byExt))
        assertEquals("pdf", FileTypes.extension("a.b.PDF"))
        assertNull(FileTypes.extension("a."))
        assertNull(FileTypes.extension("a.tar/../x"))
    }

    @Test
    fun theViewerDecodesOnlyRasterPicturesWithinItsBounds() {
        // By type: never an SVG, never what is not a picture; an unknown type only by the raster decoder.
        assertEquals(ViewerDecode.FileActions, ViewerRules.plan("image/svg+xml", 100, 100))
        assertEquals(ViewerDecode.FileActions, ViewerRules.plan("application/pdf", 100, 100))
        assertEquals(ViewerDecode.FileActions, ViewerRules.plan("text/html", 100, 100))
        assertEquals(ViewerDecode.Decode(1), ViewerRules.plan(null, 100, 100))
        assertEquals(ViewerDecode.Decode(1), ViewerRules.plan("image/jpeg", 4096, 3000))
        // Moving pictures where the platform can.
        assertEquals(ViewerDecode.Decode(1), ViewerRules.plan("image/gif", 10, 10))
        assertEquals(ViewerDecode.Decode(1), ViewerRules.plan("image/webp", 10, 10))
        // By bounds: no size, more than 100 million pixels, of a JPEG 400.
        assertEquals(ViewerDecode.FileActions, ViewerRules.plan("image/png", 0, 100))
        assertEquals(ViewerDecode.FileActions, ViewerRules.plan("image/png", -1, -1))
        assertEquals(ViewerDecode.FileActions, ViewerRules.plan("image/png", 10_001, 10_000))
        assertEquals(ViewerDecode.FileActions, ViewerRules.plan("image/jpeg", 20_001, 20_000))
        // The largest it decodes; the photos of any phone.
        assertEquals(ViewerDecode.Decode(4), ViewerRules.plan("image/png", 10_000, 10_000))
        assertEquals(ViewerDecode.Decode(8), ViewerRules.plan("image/jpeg", 20_000, 20_000))
        assertEquals(ViewerDecode.Decode(4), ViewerRules.plan("image/jpeg", 16_320, 12_240))
        // One kept whole in memory by what it holds, against the phone's limit.
        val limit = PictureFrames.limit(heap = 1)
        assertEquals(ViewerDecode.Decode(1), ViewerRules.plan("image/gif", 4_000, 4_000, limit = limit))
        assertEquals(ViewerDecode.FileActions, ViewerRules.plan("image/gif", 5_000, 5_000, limit = limit))
        assertEquals(ViewerDecode.FileActions, ViewerRules.plan("image/jpeg", 5_000, 5_000, PictureHeader.ofType("image/gif"), limit))
    }

    @Test
    fun samplingKeepsBothSidesWithinTheLimit() {
        assertEquals(1, ViewerRules.sample(4096, 4096))
        assertEquals(2, ViewerRules.sample(4097, 10))
        assertEquals(2, ViewerRules.sample(10, 8192))
        assertEquals(4, ViewerRules.sample(8193, 8193))
        // What is drawn has twice the bytes with 16 bits: under the system's 100 MiB, a photo of 12 megapixels whole.
        assertEquals(1, ViewerRules.sample(4000, 3000, perPixel = 8))
        assertEquals(2, ViewerRules.sample(4096, 4096, perPixel = 8))
        assertEquals(1, ViewerRules.sample(4096, 100, perPixel = 8))
        for (w in listOf(1, 4095, 4096, 4097, 5000, 8191, 8192, 8193, 9999, 10_000)) {
            val s = ViewerRules.sample(w, 7)
            assertTrue("$w", (w + s - 1) / s <= ViewerRules.MAX_DECODED)
            // The smallest such: half of it would not do.
            if (s > 1) assertTrue("$w", (w + s / 2 - 1) / (s / 2) > ViewerRules.MAX_DECODED)
        }
    }

    // A 2000×1000 picture fitted into a 1000×1000 box: 1000×500.
    private val fitW = 1000f
    private val fitH = 500f
    private val box = 1000f

    @Test
    fun fittingNeverGrowsPastTheBox() {
        assertEquals(1000f to 500f, ZoomRules.fitted(2000f, 1000f, box, box))
        assertEquals(500f to 1000f, ZoomRules.fitted(100f, 200f, box, box))
        assertEquals(0f to 0f, ZoomRules.fitted(0f, 10f, box, box))
    }

    @Test
    fun pinchStaysBetweenFittedAndEightTimes() {
        val center = box / 2
        val big = ZoomRules.gesture(Zoom(), 100f, 0f, 0f, center, center, fitW, fitH, box, box)
        assertEquals(ZoomRules.MAX, big.scale)
        val small = ZoomRules.gesture(Zoom(2f), 0.01f, 0f, 0f, center, center, fitW, fitH, box, box)
        assertEquals(Zoom(), small)
        // Around the centre nothing moves.
        assertEquals(Zoom(2f, 0f, 0f), ZoomRules.gesture(Zoom(), 2f, 0f, 0f, center, center, fitW, fitH, box, box))
    }

    @Test
    fun thePointUnderTheFingersStaysThere() {
        // Doubling around a point 100 px right of the centre: that point stays, the picture moves left.
        val z = ZoomRules.gesture(Zoom(), 2f, 0f, 0f, box / 2 + 100, box / 2, fitW, fitH, box, box)
        assertEquals(-100f, z.x)
        assertEquals(0f, z.y)
    }

    @Test
    fun thePanStaysInsideTheEdges() {
        // At 2×: 2000×1000 in a 1000×1000 box: 500 px each way across, none up or down.
        assertEquals(500f to 0f, ZoomRules.limits(2f, fitW, fitH, box, box))
        val z = ZoomRules.gesture(Zoom(2f), 1f, 900f, 300f, 0f, 0f, fitW, fitH, box, box)
        assertEquals(Zoom(2f, 500f, 0f), z)
        val back = ZoomRules.gesture(z, 1f, -2000f, -300f, 0f, 0f, fitW, fitH, box, box)
        assertEquals(Zoom(2f, -500f, 0f), back)
        // At 4×: 2000 px tall, 500 px up and down.
        assertEquals(Zoom(4f, 1500f, -500f), ZoomRules.clamp(Zoom(4f, 3000f, -3000f), fitW, fitH, box, box))
        // Fitted: centred, no pan.
        assertEquals(Zoom(), ZoomRules.gesture(Zoom(), 1f, 300f, 300f, 0f, 0f, fitW, fitH, box, box))
    }

    @Test
    fun aDoubleTapTogglesBetweenFittedAndTwoAndAHalf() {
        val zoomed = ZoomRules.doubleTap(Zoom(), box / 2, box / 2, fitW, fitH, box, box)
        assertEquals(Zoom(ZoomRules.DOUBLE, 0f, 0f), zoomed)
        assertEquals(Zoom(), ZoomRules.doubleTap(zoomed, 10f, 10f, fitW, fitH, box, box))
        // Near an edge: around the tap, but inside the edges (2500 wide: 750 each way).
        val corner = ZoomRules.doubleTap(Zoom(), 0f, 0f, fitW, fitH, box, box)
        assertEquals(ZoomRules.DOUBLE, corner.scale)
        assertEquals(750f, corner.x)
        assertEquals(125f, corner.y)
        // Any zoom above the fitted size goes back.
        assertEquals(Zoom(), ZoomRules.doubleTap(Zoom(7f, 3f, 3f), 0f, 0f, fitW, fitH, box, box))
    }

    private val room = OpenRoom("a", "R")
    private val thread = OpenThread("a", "R", "T")
    private val picture = OpenMedia(room, null, MediaKind.PICTURE, "https://chat/file-upload/1/x.png", "x.png")

    private fun decide(nav: NavState) = ScreenRules.decide(StartState.Started, nav, listOf("a"), AccountPhase.SignedIn, debug = false)

    @Test
    fun theViewerAndThePlayerOverTheirRoomOrThread() {
        val inRoom = ScreenRules.openMedia(NavState(selected = "a", room = room), picture)
        assertEquals(Screen.Viewer(picture), decide(inRoom))
        assertEquals(NavState(selected = "a", room = room), ScreenRules.back(inRoom, decide(inRoom)))
        val video = picture.copy(kind = MediaKind.VIDEO, thread = thread)
        val inThread = ScreenRules.openMedia(NavState(selected = "a", room = room, thread = thread), video)
        assertEquals(Screen.Video(video), decide(inThread))
        // Back to the thread it was opened from.
        assertEquals(Screen.Thread("a", "R", "T"), decide(ScreenRules.back(inThread, decide(inThread))!!))
        // Not over another room or thread, nor over a list in front.
        assertNull(ScreenRules.openMedia(NavState(selected = "a", room = OpenRoom("a", "X")), picture).media)
        assertNull(ScreenRules.openMedia(NavState(selected = "a", room = room, thread = thread), picture).media)
        assertNull(ScreenRules.openMedia(NavState(selected = "a", room = room, threadList = OpenThreadList("a", "R")), picture).media)
        // The room left (a link to another room): the viewer goes with it.
        assertNull(ScreenRules.normal(inRoom.copy(room = OpenRoom("a", "X"))).media)
        assertNull(ScreenRules.normal(inThread.copy(thread = null)).media)
        // Never saved: after a process death the room shows.
        assertEquals(Screen.Room("a", "R"), decide(SavedNav.of(inRoom).applyTo(NavState())))
    }

    @Test
    fun aPlaceIsKeptUntilItsScreenIsLeftForGood() {
        val inRoom = MediaPlace(room, null)
        val inThread = MediaPlace(room, thread)
        val nav = NavState(selected = "a", room = room)
        assertTrue(inRoom.kept(nav))
        assertFalse(inThread.kept(nav))
        assertTrue(inRoom.kept(nav.copy(thread = thread)))
        assertTrue(inThread.kept(nav.copy(thread = thread)))
        assertTrue(inRoom.kept(nav.copy(media = picture)))
        assertFalse(inRoom.kept(nav.copy(room = null)))
        assertFalse(inRoom.kept(nav.copy(room = OpenRoom("b", "R"))))
    }

    @Test
    fun soundTimes() {
        assertEquals("0:00", AudioTimes.format(0))
        assertEquals("0:00", AudioTimes.format(-5))
        assertEquals("1:05", AudioTimes.format(65_999))
        assertEquals("1:02:03", AudioTimes.format(3_723_000))
    }

    @Test
    fun aStepZoomsAroundTheMiddleBetweenItsEnds() {
        assertEquals(Zoom(1.5f), ZoomRules.step(Zoom(), ZoomRules.STEP, fitW, fitH, box, box))
        assertEquals(Zoom(), ZoomRules.step(Zoom(), -ZoomRules.STEP, fitW, fitH, box, box))
        assertEquals(Zoom(), ZoomRules.step(Zoom(1.2f), -ZoomRules.STEP, fitW, fitH, box, box))
        assertEquals(ZoomRules.MAX, ZoomRules.step(Zoom(7.8f), ZoomRules.STEP, fitW, fitH, box, box).scale, 0.001f)
        // What is in the middle stays there: 500 px at 2x are 625 px at 2.5x.
        assertEquals(Zoom(2.5f, 625f, 0f), ZoomRules.step(Zoom(2f, 500f, 0f), ZoomRules.STEP, fitW, fitH, box, box))
        // Smaller again: inside its edges.
        assertEquals(Zoom(1.5f, 250f, 0f), ZoomRules.step(Zoom(2f, 500f, 0f), -ZoomRules.STEP, fitW, fitH, box, box))
    }

    @Test
    fun aMoveShowsHalfABoxMoreAndEndsAtTheEdge() {
        fun move(z: Zoom, side: ViewerKey) = ZoomRules.move(z, side, fitW, fitH, box, box)
        // At 2x: 500 px each way across; the left part comes when the picture goes right.
        val left = move(Zoom(2f), ViewerKey.LEFT)
        assertEquals(Zoom(2f, 500f, 0f), left)
        assertNull(move(left!!, ViewerKey.LEFT))
        assertEquals(Zoom(2f), move(left, ViewerKey.RIGHT))
        assertEquals(Zoom(2f, -500f, 0f), move(Zoom(2f), ViewerKey.RIGHT))
        // Its height just fits: nothing above or below.
        assertNull(move(Zoom(2f), ViewerKey.UP))
        assertNull(move(Zoom(2f), ViewerKey.DOWN))
        // At 4x: 500 px up and down.
        assertEquals(Zoom(4f, 0f, 500f), move(Zoom(4f), ViewerKey.UP))
        assertEquals(Zoom(4f, 0f, -500f), move(Zoom(4f), ViewerKey.DOWN))
        // Not zoomed: no side has more.
        for (side in ViewerKey.entries) assertNull(move(Zoom(), side))
        for (key in listOf(ViewerKey.IN, ViewerKey.OUT)) assertNull(move(Zoom(4f), key))
    }

    @Test
    fun theArrowsAreTakenOnlyWhileZoomed() {
        fun key(z: Zoom, key: ViewerKey) = ZoomRules.key(z, key, fitW, fitH, box, box)
        for (side in listOf(ViewerKey.LEFT, ViewerKey.RIGHT, ViewerKey.UP, ViewerKey.DOWN)) assertNull(key(Zoom(), side))
        assertEquals(Zoom(2f, 500f, 0f), key(Zoom(2f), ViewerKey.LEFT))
        // At the edge: taken, nothing moves (the focus stays).
        assertEquals(Zoom(2f, 500f, 0f), key(Zoom(2f, 500f, 0f), ViewerKey.LEFT))
        assertEquals(Zoom(1.5f), key(Zoom(), ViewerKey.IN))
        assertEquals(Zoom(1.5f), key(Zoom(2f), ViewerKey.OUT))
        assertEquals(Zoom(), key(Zoom(), ViewerKey.OUT))
    }

    @Test
    fun theZoomIsSaidToAHalf() {
        assertEquals(1.0, ZoomRules.times(1f), 0.0)
        assertEquals(2.5, ZoomRules.times(2.5f), 0.0)
        assertEquals(2.5, ZoomRules.times(2.7f), 0.0)
        assertEquals(3.0, ZoomRules.times(2.8f), 0.0)
        assertEquals(8.0, ZoomRules.times(ZoomRules.MAX), 0.0)
    }

    @Test
    fun aSaveSaysHowItEnded() {
        assertEquals(text("mobile.files.saved"), SaveRules.sentence(SaveStep.COPY, SaveRules.afterCopy(copied = true), "a.png"))
        val named = text("mobile.files.notice", "name" to "a.png", "text" to text("mobile.files.save_failed"))
        assertEquals(named, SaveRules.sentence(SaveStep.COPY, SaveRules.afterCopy(copied = false), "a.png"))
        // The process that knew the name is gone.
        assertEquals(text("mobile.files.save_failed"), SaveRules.sentence(SaveStep.DISCARD, SaveStep.DISCARD, null))
        assertNull(SaveRules.sentence(SaveStep.NONE, SaveStep.NONE, "a.png"))
    }
}
