package io.github.sokolcloud.rustket.decoder

import android.animation.ValueAnimator
import android.content.Context
import android.graphics.Bitmap
import android.graphics.Color
import android.os.Build
import android.os.ParcelFileDescriptor
import android.os.Process
import android.provider.Settings
import android.os.SystemClock
import androidx.core.graphics.createBitmap
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import io.github.sokolcloud.rustket.app.LocalFile
import io.github.sokolcloud.rustket.app.ViewerRules
import io.github.sokolcloud.rustket.ui.Decoded as Viewed
import io.github.sokolcloud.rustket.ui.ViewerFileDecoder
import java.io.ByteArrayOutputStream
import java.io.File
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.filterNotNull
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith

private const val SCALE = Settings.Global.ANIMATOR_DURATION_SCALE

/** What moves, played by its real process ([MovingPictureService]). The files are small ones made here. */
@RunWith(AndroidJUnit4::class)
class MovingPictureTest {
    private val app = InstrumentationRegistry.getInstrumentation().targetContext.applicationContext as Context
    private val scope = CoroutineScope(Dispatchers.Default)
    private val made = ArrayList<PictureDecoder<Bitmap>>()
    private val files = ArrayList<File>()

    /** The device's own animator scale; null: this test changed nothing. */
    private var scale: String? = null

    /** Moving pictures are played only where the system's animations are on. */
    @Before
    fun plays() {
        assumeTrue("played from Android 9 on", Build.VERSION.SDK_INT >= Build.VERSION_CODES.P)
        if (ValueAnimator.areAnimatorsEnabled()) return
        scale = shell("settings get global $SCALE")
        shell("settings put global $SCALE 1")
        val end = SystemClock.uptimeMillis() + 20_000
        while (!ValueAnimator.areAnimatorsEnabled()) {
            assertTrue("animations on", SystemClock.uptimeMillis() < end)
            Thread.sleep(20)
        }
    }

    private fun shell(command: String): String = ParcelFileDescriptor.AutoCloseInputStream(
        InstrumentationRegistry.getInstrumentation().uiAutomation.executeShellCommand(command),
    ).use { it.readBytes().decodeToString().trim() }

    @After
    fun stop() {
        scale?.let { shell(if (it == "null") "settings delete global $SCALE" else "settings put global $SCALE $it") }
        scope.cancel()
        made.forEach { it.hidden() }
        files.forEach { it.delete() }
    }

    private fun decoder(obedient: Boolean = false) = PictureDecoder.of(
        app,
        object : PictureDecoderEvents {
            override fun availableChanged() = Unit

            override fun restEnded(file: String) = Unit
        },
        if (obedient) ObedientPictureService::class.java else PictureService::class.java,
        moving = if (obedient) ObedientMovingService::class.java else MovingPictureService::class.java,
    ).also {
        made += it
        it.shown()
    }

    /** A frame as it was seen: the colours at the middle of its left and of its right half. */
    private data class Seen(val left: Int, val right: Int, val width: Int, val height: Int, val at: Long)

    /** The viewer's screen over [bytes], without the drawing. */
    private inner class Screen(private val decoder: PictureDecoder<Bitmap>, bytes: ByteArray, private val type: String = "image/gif") {
        private val file = File.createTempFile("moving", null, app.cacheDir).also {
            files += it
            it.writeBytes(bytes)
        }
        val player = (viewed(still = false) as Viewed.Moving).player
        val seen = CopyOnWriteArrayList<Seen>()

        /**
         * [seen] without the repeats: a frame comes once more when the system has the next one not ready in time,
         * as on a busy machine.
         */
        val inTurn get() = seen.toList().let { all -> all.filterIndexed { i, it -> i == 0 || all[i - 1].let { was -> was.left != it.left || was.right != it.right } } }
        val stills = AtomicInteger()
        private var on: Job? = null

        fun viewed(still: Boolean): Viewed = runBlocking {
            ViewerRules.decode(type, ViewerFileDecoder(LocalFile(file.path, type, file.length()), decoder, still = still), Viewed.FileOnly, Viewed.Gone)
        }

        fun start() = apply {
            on = scope.launch {
                launch {
                    player.frame.filterNotNull().collect {
                        val p = it.picture
                        seen += Seen(p.getPixel(p.width / 4, p.height / 2), p.getPixel(p.width * 3 / 4, p.height / 2), p.width, p.height, SystemClock.uptimeMillis())
                        player.shows(it)
                        player.drawn(it)
                    }
                }
                player.run { stills.incrementAndGet() }
            }
        }

        fun stop() = apply { on?.cancel() }

        fun until(what: String, condition: () -> Boolean) {
            val end = SystemClock.uptimeMillis() + 60_000
            while (!condition()) {
                assertTrue("$what: ${seen.size} frames, ${player.button.value}, ${decoder.moving?.lastEnd}", SystemClock.uptimeMillis() < end)
                Thread.sleep(5)
            }
        }
    }

    private class Part(val color: Int, val left: Int = 0, val width: Int = -1, val wait: Int = 5, val dispose: Int = 0)

    /** A GIF of one-coloured [parts] on nothing: colours 1 to 3 are red, green, blue; it repeats for ever unless [once]. */
    private fun gif(w: Int, h: Int, vararg parts: Part, once: Boolean = false): ByteArray = ByteArrayOutputStream().apply {
        fun le(v: Int) {
            write(v and 0xFF)
            write(v shr 8)
        }
        write("GIF89a".toByteArray())
        le(w); le(h)
        write(byteArrayOf(0x81.toByte(), 0, 0))
        write(byteArrayOf(0, 0, 0, -1, 0, 0, 0, -1, 0, 0, 0, -1))
        if (!once) write(byteArrayOf(0x21, -1, 11) + "NETSCAPE2.0".toByteArray() + byteArrayOf(3, 1, 0, 0, 0))
        for (p in parts) {
            val width = if (p.width < 0) w else p.width
            write(byteArrayOf(0x21, 0xF9.toByte(), 4, (p.dispose shl 2 or 1).toByte()))
            le(p.wait)
            write(byteArrayOf(0, 0, 0x2C))
            le(p.left); le(0); le(width); le(h)
            write(0)
            write(2)
            // Codes of three bits; a "clear" before every second pixel keeps them so short.
            val data = ByteArrayOutputStream()
            var bits = 0
            var n = 0
            fun code(c: Int) {
                bits = bits or (c shl n)
                n += 3
                while (n >= 8) {
                    data.write(bits and 0xFF)
                    bits = bits shr 8
                    n -= 8
                }
            }
            for (i in 0 until width * h) {
                if (i % 2 == 0) code(4)
                code(p.color)
            }
            code(5)
            if (n > 0) data.write(bits)
            for (block in data.toByteArray().toList().chunked(255)) {
                write(block.size)
                write(block.toByteArray())
            }
            write(0)
        }
        write(0x3B)
    }.toByteArray()

    private val rgb = arrayOf(Part(1), Part(2), Part(3))
    private val colours = listOf(Color.RED, Color.GREEN, Color.BLUE)

    /** The word is obeyed at frame [at]. */
    private fun ByteArray.saying(at: Int, word: String) = this + "IEND----$at $word".toByteArray()

    @Test
    fun aGifPlaysInItsOwnProcessAndRepeats() {
        val decoder = decoder()
        val s = Screen(decoder, gif(40, 30, *rgb))
        val began = SystemClock.uptimeMillis()
        s.start()
        s.until("many rounds") { s.seen.size >= 61 }
        s.stop()
        assertEquals(List(7) { colours[it % 3] }, s.inTurn.take(7).map { it.left })
        assertTrue(s.seen.all { it.left == it.right && it.width == 40 && it.height == 30 })
        // Sixty of them for a twentieth of a second each: not sooner. One seen late is followed by the next sooner.
        assertTrue(s.seen[60].at - began >= 2_900)
        // All from one process, which is not the still pictures'.
        assertEquals(1, decoder.moving!!.sessions)
        assertEquals(0, decoder.link.sessions)
        assertTrue(decoder.moving.pid.let { it > 0 && it != Process.myPid() })
        assertEquals(0, decoder.moving.ends)
    }

    @Test
    fun aGifOfOneFrameIsAStillPicture() {
        val decoder = decoder()
        for (n in 1..2) {
            val s = Screen(decoder, gif(40, 30 + n, Part(2))).start()
            s.until("still") { s.stills.get() == 1 }
            assertNull(s.player.button.value)
            assertEquals(0, s.seen.size)
            val still = (s.viewed(still = true) as Viewed.Still).bitmap
            assertEquals(Color.GREEN, still.getPixel(5, 5))
        }
        assertEquals(0, decoder.moving!!.ends)
        assertEquals(0, decoder.link.ends)
    }

    @Test
    fun framesWithoutATimeGoOnPlaying() {
        val s = Screen(decoder(), gif(40, 30, Part(1, wait = 0), Part(2, wait = 0))).start()
        s.until("it goes on") { s.inTurn.size >= 12 }
        assertEquals(true, s.player.button.value)
        assertEquals(List(12) { colours[it % 2] }, s.inTurn.take(12).map { it.left })
    }

    @Test
    fun aSeeThroughOneLeavesNoTrail() {
        // The left half, then the right one, each gone after its time.
        val s = Screen(decoder(), gif(40, 30, Part(1, 0, 20, dispose = 2), Part(3, 20, 20, dispose = 2))).start()
        s.until("two rounds") { s.inTurn.size >= 5 }
        assertEquals(List(5) { if (it % 2 == 0) Color.RED to 0 else 0 to Color.BLUE }, s.inTurn.take(5).map { it.left to it.right })
    }

    @Test
    fun oneWithAnEndStopsThereAndStartsAgain() {
        val s = Screen(decoder(), gif(40, 30, *rgb, once = true)).start()
        s.until("its end") { s.player.button.value == false }
        val n = s.seen.size
        assertEquals(colours, s.seen.map { it.left }.distinct())
        assertEquals(Color.BLUE, s.seen.last().left)
        Thread.sleep(500)
        assertEquals(n, s.seen.size)
        s.player.toggle()
        s.until("again") { s.seen.size > n && s.player.button.value == false }
        assertEquals(colours, s.seen.drop(n).map { it.left }.distinct())
    }

    @Test
    fun aLargeOneIsBroughtTo1280() {
        val s = Screen(decoder(), gif(1600, 900, *rgb)).start()
        s.until("a round") { s.inTurn.size >= 4 }
        assertTrue(s.seen.all { it.width == 1280 && it.height == 720 })
        assertEquals(List(4) { colours[it % 3] }, s.inTurn.take(4).map { it.left })
    }

    /** One WebP of the pictures of several. */
    private fun webp(w: Int, h: Int, colours: List<Int>): ByteArray {
        fun le(v: Int, n: Int) = ByteArray(n) { (v shr 8 * it).toByte() }
        fun chunk(name: String, data: ByteArray) = name.toByteArray() + le(data.size, 4) + data + ByteArray(data.size % 2)
        val frames = colours.map { colour ->
            @Suppress("DEPRECATION")
            val file = ByteArrayOutputStream().also { createBitmap(w, h).apply { eraseColor(colour) }.compress(Bitmap.CompressFormat.WEBP, 100, it) }.toByteArray()
            // The picture's own chunk, whatever stands before it.
            var at = 12
            while (String(file, at, 4) !in listOf("VP8 ", "VP8L")) at += 8 + file.size(at).let { it + it % 2 }
            chunk("ANMF", ByteArray(6) + le(w - 1, 3) + le(h - 1, 3) + le(60, 3) + byteArrayOf(0) + file.copyOfRange(at, at + 8 + file.size(at).let { it + it % 2 }))
        }
        val body = chunk("VP8X", byteArrayOf(2, 0, 0, 0) + le(w - 1, 3) + le(h - 1, 3)) + chunk("ANIM", ByteArray(6)) + frames.reduce(ByteArray::plus)
        return "RIFF".toByteArray() + le(4 + body.size, 4) + "WEBP".toByteArray() + body
    }

    private fun ByteArray.size(at: Int) = (0..3).sumOf { (this[at + 4 + it].toInt() and 0xFF) shl 8 * it }

    @Test
    fun aMovingWebpPlays() {
        val s = Screen(decoder(), webp(64, 48, colours), "image/webp").start()
        s.until("two rounds") { s.seen.size >= 6 }
        fun near(a: Int, b: Int) = listOf(16, 8, 0).all { kotlin.math.abs((a shr it and 255) - (b shr it and 255)) < 12 }
        assertTrue("${s.seen}", s.seen.take(6).withIndex().all { (i, it) -> near(it.left, colours[i % 3]) })
    }

    @Test
    fun aPauseStandsStillAndGoesOnInTheSameProcess() {
        val decoder = decoder()
        val s = Screen(decoder, gif(40, 30, *rgb)).start()
        s.until("it plays") { s.seen.size >= 2 }
        s.player.toggle()
        Thread.sleep(300)
        val n = s.seen.size
        Thread.sleep(700)
        assertEquals(n, s.seen.size)
        val m = s.inTurn.size
        s.player.toggle()
        s.until("it goes on") { s.inTurn.size >= m + 3 }
        assertEquals(List(m + 3) { colours[it % 3] }, s.inTurn.take(m + 3).map { it.left })
        assertEquals(1, decoder.moving!!.sessions)
    }

    @Test
    fun goingOnBlamesNobody() {
        val decoder = decoder()
        val pids = HashSet<Int>()
        for (i in 1..12) {
            val s = Screen(decoder, gif(40, 30, *rgb).saying(0, "$i")).start()
            if (i % 2 == 0) {
                s.until("a frame") { s.seen.isNotEmpty() }
                pids += decoder.moving!!.pid
            } else {
                Thread.sleep(20L * i)
            }
            s.stop()
            s.player.clear()
        }
        assertEquals(6, pids.size)
        val back = Screen(decoder, gif(40, 30, *rgb).saying(0, "1")).start()
        back.until("it plays") { back.seen.size >= 4 }
        assertEquals(Color.RED, back.seen.first().left)
        assertEquals(0, decoder.moving!!.ends)
    }

    /** Its process ends over it twice: its last frame stays, the app does not notice, and its still picture is another matter. */
    @Test
    fun whatEndsItsProcessStaysAStillPicture() {
        val own = Process.myPid()
        for (word in listOf("die", "throw", "lie", "hang", "vanish")) {
            val decoder = decoder(obedient = true)
            val s = Screen(decoder, gif(40, 30, *rgb).saying(3, word)).start()
            // Without a record of it nobody can say that it crashed: then the button is there for a tap.
            s.until(word) { decoder.moving!!.ends >= 2 && s.player.button.value != true }
            val button = s.player.button.value
            assertTrue("$word: $button", button == null || word == "vanish" || word == "die")
            if (word == "vanish") assertEquals(false, button)
            assertEquals(word, listOf(Color.RED, Color.GREEN, Color.RED, Color.GREEN), s.seen.map { it.left })
            assertEquals(2, decoder.moving!!.sessions)
            assertFalse(s.player.frame.value!!.picture.isRecycled)
            assertEquals(own, Process.myPid())
            val again = Screen(decoder, gif(40, 30, *rgb).saying(3, word)).start()
            again.until("shown still") { again.stills.get() == 1 }
            assertEquals(2, decoder.moving.sessions)
            assertEquals(Color.RED, (again.viewed(still = true) as Viewed.Still).bitmap.getPixel(5, 5))
            assertEquals(0, decoder.link.ends)
            // Another one plays as if nothing had been.
            val good = Screen(decoder, gif(40, 30, *rgb)).start()
            good.until("another one") { good.seen.size >= 4 }
            assertNotEquals(own, decoder.moving.pid)
            good.stop()
        }
    }

    @Test
    fun oneCutShortEndsNothing() {
        val decoder = decoder()
        val whole = gif(200, 100, *rgb)
        for (length in listOf(60, whole.size / 2, whole.size - 40)) {
            val s = Screen(decoder, whole.copyOf(length)).start()
            s.until("an answer") { s.stills.get() == 1 || s.seen.size >= 3 || s.seen.isNotEmpty() && s.player.button.value != true }
            s.stop()
        }
        assertEquals(0, decoder.moving!!.ends)
    }
}
