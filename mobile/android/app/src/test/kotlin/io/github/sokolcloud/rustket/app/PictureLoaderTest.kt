package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.waitUntil
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.cancel
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** The picture loader with a fake download and decode: bounded, shared, cancelled, not hammered. */
class PictureLoaderTest {
    private class Image(val bytes: Int, val sizePx: Int, val from: String)

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val clock = AtomicLong(0)

    /** Each download waits for its gate when one is set for its URL, then answers [answers] or the URL's bytes. */
    private val gates = ConcurrentHashMap<String, CompletableDeferred<Unit>>()
    private val answers = ConcurrentHashMap<String, Throwable>()
    private val fetched = CopyOnWriteArrayList<String>()
    private val cancelled = CopyOnWriteArrayList<String>()

    private fun loader(maxBytes: Long = 1_000) = PictureLoader(
        scope = scope,
        fetch = { serverId, url ->
            fetched += "$serverId $url"
            try {
                gates[url]?.await()
            } catch (e: kotlin.coroutines.cancellation.CancellationException) {
                cancelled += "$serverId $url"
                throw e
            }
            answers[url]?.let { throw it }
            Fetched("$serverId|$url".toByteArray(), null)
        },
        decode = { f, k -> if (String(f.bytes).endsWith(".svg")) null else Image(100, k.sizePx, String(f.bytes)) },
        sizeOf = { it.bytes },
        classify = PictureErrors::classify,
        maxBytes = maxBytes,
        clock = clock::get,
    )

    @After
    fun stop() = scope.cancel()

    private fun key(url: String, server: String = "s1", px: Int = 120) = PictureLoader.Key(server, url, px)

    private fun PictureLoader.Result<Image>.image(): Image = (this as PictureLoader.Result.Loaded).image

    @Test
    fun manyRowsShareOneDownload() = runBlocking<Unit> {
        val l = loader()
        val gate = CompletableDeferred<Unit>()
        gates["/avatar/room/r1"] = gate
        val waiting = (1..20).map { async(Dispatchers.Default) { l.load(key("/avatar/room/r1")) } }
        waitUntil("the download started") { fetched.size == 1 }
        gate.complete(Unit)
        val results = waiting.awaitAll()
        assertEquals(1, l.downloads)
        assertTrue(results.all { it is PictureLoader.Result.Loaded })
        // Later requests come from the cache.
        l.load(key("/avatar/room/r1")).image()
        assertEquals(1, l.downloads)
        assertEquals(1, fetched.size)
    }

    @Test
    fun theImageIsDecodedAtTheSizeAsked() = runBlocking<Unit> {
        assertEquals(96, loader().load(key("/avatar/bob", px = 96)).image().sizePx)
    }

    @Test
    fun theCacheIsBoundedAndForgetsTheLeastRecentlyUsed() = runBlocking<Unit> {
        val l = loader(maxBytes = 300)
        for (i in 1..3) l.load(key("/avatar/u$i"))
        l.load(key("/avatar/u1")) // used again
        l.load(key("/avatar/u4"))
        assertTrue(l.bytes <= 300)
        assertEquals(300, l.bytes)
        assertNull(l.cached(key("/avatar/u2")))
        assertTrue(l.cached(key("/avatar/u1")) != null)
        assertTrue(l.cached(key("/avatar/u4")) != null)
    }

    @Test
    fun aDownloadNobodyWaitsForIsCancelled() = runBlocking<Unit> {
        val l = loader()
        gates["/avatar/room/slow"] = CompletableDeferred()
        // Both wait before the first goes, at any speed of the machine.
        val a = async(Dispatchers.Default, CoroutineStart.UNDISPATCHED) { l.load(key("/avatar/room/slow")) }
        val b = async(Dispatchers.Default, CoroutineStart.UNDISPATCHED) { l.load(key("/avatar/room/slow")) }
        waitUntil("the download started") { fetched.size == 1 }
        a.cancel()
        // One still waits: the download goes on.
        Thread.sleep(100)
        assertEquals(emptyList<String>(), cancelled.toList())
        b.cancel()
        waitUntil("the download was cancelled") { cancelled.size == 1 }
        assertNull(l.cached(key("/avatar/room/slow")))
        // Asked again later: a new download.
        gates.remove("/avatar/room/slow")
        l.load(key("/avatar/room/slow")).image()
        assertEquals(2, l.downloads)
    }

    @Test
    fun aFailureIsNotTriedAgainUntilItsPauseHasPassed() = runBlocking<Unit> {
        val l = loader()
        answers["/avatar/x"] = FfiException.Network("down")
        val first = l.load(key("/avatar/x")) as PictureLoader.Result.Failed
        assertEquals(15_000L, first.retryAtMs)
        repeat(50) { l.load(key("/avatar/x")) }
        assertEquals(1, l.downloads)
        clock.set(15_000)
        answers.remove("/avatar/x")
        l.load(key("/avatar/x")).image()
        assertEquals(2, l.downloads)
    }

    @Test
    fun theRetryPauseGrowsAndALastingFailureWaitsLonger() = runBlocking<Unit> {
        val l = loader()
        answers["/avatar/x"] = FfiException.Timeout()
        assertEquals(15_000L, (l.load(key("/avatar/x")) as PictureLoader.Result.Failed).retryAtMs)
        clock.set(15_000)
        assertEquals(15_000L + 30_000L, (l.load(key("/avatar/x")) as PictureLoader.Result.Failed).retryAtMs)
        assertEquals(600_000L, PictureLoader.defaultRetryDelay(PictureFailure.TRANSIENT, 20))
        // An image Android cannot decode (an SVG letter avatar): an hour.
        assertEquals(15_000L + 3_600_000L, (l.load(key("/avatar/bob.svg")) as PictureLoader.Result.Failed).retryAtMs)
        answers["/avatar/big"] = FfiException.Unsupported("too large")
        assertEquals(15_000L + 3_600_000L, (l.load(key("/avatar/big")) as PictureLoader.Result.Failed).retryAtMs)
        // Signed out: never by itself.
        answers["/avatar/gone"] = FfiException.NotSignedIn()
        assertNull((l.load(key("/avatar/gone")) as PictureLoader.Result.Failed).retryAtMs)
        clock.set(Long.MAX_VALUE / 2)
        l.load(key("/avatar/gone"))
        assertEquals(1, fetched.count { it.endsWith("/avatar/gone") })
    }

    @Test
    fun accountsNeverShareAnImage() = runBlocking<Unit> {
        val l = loader()
        val a = l.load(key("/avatar/room/r1", server = "s1")).image()
        val b = l.load(key("/avatar/room/r1", server = "s2")).image()
        assertEquals("s1|/avatar/room/r1", a.from)
        assertEquals("s2|/avatar/room/r1", b.from)
        assertEquals(2, l.downloads)
    }

    /**
     * An encrypted picture (the facade's marked address; `fetch_asset` decrypts it in memory and
     * writes nothing) stays in this memory cache only, and goes with its account's sign-out. The
     * loader and its wiring have no disk cache: a guard over their source.
     */
    @Test
    fun anEncryptedPictureIsKeptInMemoryOnlyAndGoesAtSignOut() = runBlocking<Unit> {
        val l = loader()
        val marked = image("/file-upload/f1/cat.png#rustket-e2e-0123abcd")
        assertTrue(l.load(marked) is PictureLoader.Result.Loaded)
        assertTrue(l.cached(marked) != null)
        l.dropAccount("s1")
        assertNull(l.cached(marked))
        for (path in listOf("app/Pictures.kt", "RustketApp.kt")) {
            val rel = "src/main/kotlin/io/github/sokolcloud/rustket/$path"
            val file = listOf(java.io.File(rel), java.io.File("app/$rel")).firstOrNull { it.isFile } ?: error("$rel not found")
            var code = SourceGuard.stripComments(file.readText())
            if (path == "RustketApp.kt") code = code.substringAfter("pictures = PictureLoader(").substringBefore("core = AppCore(")
            for (banned in listOf("java.io", "File(", "OutputStream", "cacheDir", "filesDir", "DiskLru", "coil", "Glide")) {
                assertFalse("$banned in $path's picture loader", code.contains(banned))
            }
        }
    }

    @Test
    fun aSignOutDropsTheAccountsImagesAndDownloads() = runBlocking<Unit> {
        val l = loader()
        l.load(key("/avatar/a"))
        l.load(key("/avatar/a", server = "s2"))
        val gate = CompletableDeferred<Unit>()
        gates["/avatar/slow"] = gate
        val waiting = async(Dispatchers.Default) { l.load(key("/avatar/slow")) }
        waitUntil("the download started") { fetched.any { it.endsWith("/avatar/slow") } }
        val before = l.changes.value
        l.dropAccount("s1")
        assertTrue(l.changes.value > before)
        assertNull(l.cached(key("/avatar/a")))
        assertTrue(l.cached(key("/avatar/a", server = "s2")) != null)
        waitUntil("the download was cancelled") { cancelled.isNotEmpty() }
        assertTrue(withTimeout(5_000) { waiting.await() } is PictureLoader.Result.Failed)
        assertNull(l.cached(key("/avatar/slow")))
    }

    @Test
    fun aDownloadThatEndsAfterItsAccountSignedOutIsNotKept() = runBlocking<Unit> {
        // The download does not stop at once (it is past its cancellation point).
        val l = PictureLoader(
            scope = scope,
            fetch = { _, url ->
                Thread.sleep(200) // not cancellable
                Fetched(url.toByteArray(), null)
            },
            decode = { f, k -> Image(10, k.sizePx, String(f.bytes)) },
            sizeOf = { it.bytes },
            classify = PictureErrors::classify,
            maxBytes = 1_000,
            clock = clock::get,
        )
        val waiting = async(Dispatchers.Default) { l.load(key("/avatar/late")) }
        waitUntil("the download started") { l.downloads == 1 }
        l.dropAccount("s1")
        waiting.await()
        Thread.sleep(300)
        assertNull(l.cached(key("/avatar/late")))
    }

    @Test
    fun aDownloadThatEndsAfterItsAvatarChangedIsNotKept() = runBlocking<Unit> {
        // The old picture's bytes are being decoded when the notice comes: past its last
        // cancellation point, it must not go into the cache (its URL has no etag).
        val decoding = java.util.concurrent.CountDownLatch(1)
        val release = java.util.concurrent.CountDownLatch(1)
        val l = PictureLoader(
            scope = scope,
            fetch = { _, url -> Fetched(url.toByteArray(), null) },
            decode = { f, k ->
                decoding.countDown()
                release.await()
                Image(10, k.sizePx, String(f.bytes))
            },
            sizeOf = { it.bytes },
            classify = PictureErrors::classify,
            maxBytes = 1_000,
            clock = clock::get,
        )
        val url = "https://chat.example.com/avatar/bob?size=128"
        val waiting = async(Dispatchers.Default) { l.load(key(url)) }
        decoding.await()
        l.invalidate("s1", username = "bob", userId = null, rid = null)
        release.countDown()
        withTimeout(5_000) { waiting.await() }
        // Bounds the window in which a late store could still happen.
        Thread.sleep(200)
        assertNull(l.cached(key(url)))
    }

    @Test
    fun aRetryForgetsWhatMayHavePassedButNotWhatCannotBeShown() = runBlocking<Unit> {
        val l = loader()
        answers["/avatar/net"] = FfiException.Network("down")
        answers["/avatar/out"] = FfiException.NotSignedIn()
        l.load(key("/avatar/net"))
        l.load(key("/avatar/out"))
        l.load(key("/avatar/bob.svg"))
        l.load(key("/avatar/net", server = "s2"))
        assertEquals(4, l.downloads)
        answers.clear()
        val before = l.changes.value
        // Signed in again, back online: asked again now, not after the pause (or never).
        l.retry("s1")
        assertTrue(l.changes.value > before)
        l.load(key("/avatar/net")).image()
        l.load(key("/avatar/out")).image()
        // An image that cannot be shown keeps its hour; another account keeps its pause.
        assertTrue(l.load(key("/avatar/bob.svg")) is PictureLoader.Result.Failed)
        assertTrue(l.load(key("/avatar/net", server = "s2")) is PictureLoader.Result.Failed)
        assertEquals(6, l.downloads)
    }

    @Test
    fun anAvatarChangedNoticeForgetsTheImagesItNames() = runBlocking<Unit> {
        val l = loader()
        val urls = listOf(
            "https://chat.example.com/avatar/bob?size=128",
            "https://chat.example.com/avatar/uid/U1?size=128",
            "https://chat.example.com/avatar/room/R1?size=128&etag=x",
            "https://chat.example.com/avatar/alice?size=128",
        )
        for (u in urls) l.load(key(u))
        answers[urls[3]] = FfiException.Network("down")
        l.invalidate("s1", username = "bob", userId = null, rid = null)
        assertNull(l.cached(key(urls[0])))
        l.invalidate("s1", username = null, userId = "U1", rid = "R1")
        assertNull(l.cached(key(urls[1])))
        assertNull(l.cached(key(urls[2])))
        assertTrue(l.cached(key(urls[3])) != null)
        // Another account's images stay.
        l.load(key(urls[0], server = "s2"))
        l.invalidate("s1", "bob", null, null)
        assertTrue(l.cached(key(urls[0], server = "s2")) != null)
    }

    @Test
    fun avatarUrlsAreReadByTheirPath() {
        assertTrue(AvatarUrls.names("https://h/avatar/bob?size=128", "bob", null, null))
        assertTrue(AvatarUrls.names("https://h/chat/avatar/j%C3%BCrgen?size=128", "jürgen", null, null))
        assertTrue(AvatarUrls.names("https://h/avatar/uid/U1", null, "U1", null))
        assertTrue(AvatarUrls.names("https://h/avatar/room/R1?etag=a%20b", null, null, "R1"))
        // A room id is not a user name, nor the reverse.
        assertTrue(!AvatarUrls.names("https://h/avatar/room/R1", "R1", null, null))
        assertTrue(!AvatarUrls.names("https://h/avatar/R1", null, null, "R1"))
        assertTrue(!AvatarUrls.names("https://h/avatar/bobby", "bob", null, null))
        assertTrue(!AvatarUrls.names("https://h/file-upload/x/avatar.png", "avatar.png", null, null))
    }

    @Test
    fun theFacadesErrorsDecideThePause() {
        assertEquals(PictureFailure.TRANSIENT, PictureErrors.classify(FfiException.Network("x")))
        assertEquals(PictureFailure.TRANSIENT, PictureErrors.classify(FfiException.Server("x")))
        assertEquals(PictureFailure.FINAL, PictureErrors.classify(FfiException.NotSignedIn()))
        assertEquals(PictureFailure.FINAL, PictureErrors.classify(AppCore.AccountGone()))
        assertEquals(PictureFailure.LASTING, PictureErrors.classify(FfiException.InvalidArgument("x")))
        assertEquals(PictureFailure.LASTING, PictureErrors.classify(FfiException.Unsupported("x")))
        // An encrypted picture that cannot be previewed is shown as its file (a lasting failure):
        // a tap downloads it, and the download says the refusal's sentence.
        for (r in listOf(Refusal.IMAGE_TOO_LARGE, Refusal.FILE_KEY_MISSING, Refusal.FILE_HASH_MISMATCH)) {
            assertEquals("$r", PictureFailure.LASTING, PictureErrors.classify(FfiException.Refused(r)))
        }
    }

    private fun image(url: String, server: String = "s1") = PictureLoader.Key(server, url, 300, PictureKind.IMAGE)

    @Test
    fun aFailedMessagePictureIsTriedAgainOnlyOnDemand() = runBlocking<Unit> {
        val l = loader()
        answers["/file-upload/a.png"] = FfiException.Network("x")
        assertEquals(PictureLoader.Result.Failed(null), l.load(image("/file-upload/a.png")))
        // However much later, and however often asked: no download until the user asks.
        clock.set(10_000_000)
        repeat(5) { assertEquals(PictureLoader.Result.Failed(null), l.load(image("/file-upload/a.png"))) }
        assertEquals(1, l.downloads)
        answers.remove("/file-upload/a.png")
        l.retryNow(image("/file-upload/a.png"))
        l.load(image("/file-upload/a.png")).image()
        assertEquals(2, l.downloads)
        // Back online: a failure that may have passed is asked again; a picture that cannot be shown is not.
        answers["/file-upload/b.png"] = FfiException.Timeout()
        answers["/file-upload/c.svg"] = FfiException.Unsupported("x")
        l.load(image("/file-upload/b.png"))
        l.load(image("/file-upload/c.svg"))
        answers.clear()
        l.retry("s1")
        l.load(image("/file-upload/b.png")).image()
        // One that cannot be shown says so: the view draws the file, not "tap to try again".
        assertEquals(PictureLoader.Result.Failed(null, lasting = true), l.load(image("/file-upload/c.svg")))
        assertEquals(5, l.downloads)
    }

    /** Its connection is from before the return, and ends only now. */
    @Test
    fun aDownloadThatFailsAfterItsAccountCameBackIsAskedAgainOnce() = runBlocking<Unit> {
        val l = loader()
        val (net, svg) = "/file-upload/a.png" to "/file-upload/c.svg"
        answers[net] = FfiException.Timeout()
        answers[svg] = FfiException.Unsupported("x")
        val all = listOf(image(net), key(net), image(svg), image(net, server = "s2"))
        val gate = CompletableDeferred<Unit>()
        gates[net] = gate
        gates[svg] = gate
        val waiting = all.map { async(Dispatchers.Default) { l.load(it) } }
        waitUntil("the downloads started") { fetched.size == 4 }
        l.retry("s1")
        val before = l.changes.value
        gate.complete(Unit)
        waiting.awaitAll()
        // Whoever shows them hears of it: the message's picture and the avatar are news, once each.
        assertEquals(before + 2, l.changes.value)
        // They fail once more, and nobody came back meanwhile: not again.
        repeat(3) { all.forEach { key -> assertTrue(l.load(key) is PictureLoader.Result.Failed) } }
        assertEquals(6, l.downloads)
        assertEquals(before + 2, l.changes.value)
        l.retry("s1")
        answers.clear()
        l.load(image(net)).image()
        l.load(key(net)).image()
        assertTrue(l.load(image(net, server = "s2")) is PictureLoader.Result.Failed)
        assertEquals(PictureLoader.Result.Failed(null, lasting = true), l.load(image(svg)))
        assertEquals(8, l.downloads)
    }

    @Test
    fun aPictureThatFailedOverItsCertificateIsAskedAgainOnceTheAccountIsBackOnline() = runBlocking<Unit> {
        val l = loader()
        val tls = FfiException.Tls("certificate")
        assertEquals(PictureFailure.TRANSIENT, PictureErrors.classify(tls))
        answers["/avatar/bob"] = tls
        answers["/file-upload/a.png"] = tls
        // Tried again soon by itself, and a message's picture by a tap: no file in its place.
        assertEquals(PictureLoader.Result.Failed(15_000), l.load(key("/avatar/bob")))
        assertEquals(PictureLoader.Result.Failed(null, lasting = false), l.load(image("/file-upload/a.png")))
        answers.clear()
        l.retry("s1")
        l.load(key("/avatar/bob")).image()
        l.load(image("/file-upload/a.png")).image()
        assertEquals(4, l.downloads)
    }

    @Test
    fun ofTheLargePicturesTwoKeepTheirBytesAndNoOtherWaitsForThem() = runBlocking<Unit> {
        val decoding = java.util.concurrent.atomic.AtomicInteger()
        val most = java.util.concurrent.atomic.AtomicInteger()
        val entered = CopyOnWriteArrayList<String>()
        val release = java.util.concurrent.CountDownLatch(1)
        // 5000 × 5000 as a GIF, and a small one, by their headers.
        fun gif(side: Int) = "GIF89a".toByteArray() + ByteArray(4) { i -> (side shr 8 * (i % 2)).toByte() }
        val l = PictureLoader(
            scope = scope,
            fetch = { _, url ->
                if (url.startsWith("letter")) Fetched(LETTER_SVG.toByteArray(), PictureRoutes.SVG)
                else Fetched(gif(if (url.startsWith("large")) 5_000 else 50), "image/gif")
            },
            decode = { f, k ->
                if (f.header.width == 5_000) {
                    entered += k.url
                    most.accumulateAndGet(decoding.incrementAndGet(), ::maxOf)
                    release.await(30, java.util.concurrent.TimeUnit.SECONDS)
                    decoding.decrementAndGet()
                }
                k.url
            },
            sizeOf = { 1 },
            classify = PictureErrors::classify,
            maxBytes = 1_000,
            clock = clock::get,
        )
        // More of them than there are places for downloads.
        val large = (1..8).map { i -> async(Dispatchers.Default) { l.load(image("large$i")) } }
        waitUntil("all fetched, two handed over") { l.outside == 6 && entered.size == PictureLoader.HEAVY_HELD }
        // The small ones and the letter avatars pass them.
        for (url in List(6) { "small$it" }) assertEquals(PictureLoader.Result.Loaded(url), withTimeout(20_000) { l.load(image(url)) })
        val letters = (1..6).map { "letter$it" }
        assertEquals(letters.map { PictureLoader.Result.Loaded(it) }, withTimeout(20_000) { letters.map { async(Dispatchers.Default) { l.load(key(it)) } }.awaitAll() })
        assertEquals(PictureLoader.HEAVY_HELD, entered.size)
        release.countDown()
        assertEquals((1..8).map { PictureLoader.Result.Loaded("large$it") }, withTimeout(20_000) { large.awaitAll() })
        // One at a time is the decoder's to see to (DecoderPolicyTest).
        assertTrue(most.get() <= PictureLoader.HEAVY_HELD)
        // Two kept their bytes, the six others were downloaded again at their turn.
        assertEquals(6 + 6 + 8 + 6, l.downloads)
    }

    @Test
    fun aLargePictureGivesItsTurnBackHoweverItEnds() = runBlocking<Unit> {
        val release = java.util.concurrent.CountDownLatch(1)
        val entered = CopyOnWriteArrayList<String>()
        val l = PictureLoader(
            scope = scope,
            fetch = { _, url -> Fetched(url.toByteArray(), null) },
            decode = { _, k ->
                entered += k.url
                if (k.url.startsWith("first")) release.await(30, java.util.concurrent.TimeUnit.SECONDS)
                if (k.url.startsWith("broken")) throw java.io.IOException("broken")
                k.url
            },
            sizeOf = { 1 },
            classify = PictureErrors::classify,
            maxBytes = 1_000,
            clock = clock::get,
            heavy = { true },
        )
        val first = (1..PictureLoader.HEAVY_HELD).map { i -> async(Dispatchers.Default) { l.load(image("first$i")) } }
        waitUntil("the first are decoding") { entered.size == PictureLoader.HEAVY_HELD }
        // Others wait without their bytes: gone before their turn.
        val gone = (1..5).map { i -> async(Dispatchers.Default) { l.load(image("gone$i")) } }
        waitUntil("all fetched") { l.outside == 5 }
        gone.forEach { it.cancel() }
        gone.forEach { it.join() }
        release.countDown()
        first.awaitAll()
        // Failed ones, as many as there are turns.
        val broken = List(PictureLoader.HEAVY_HELD) { "broken$it" }
        for (url in broken) assertEquals(PictureLoader.Result.Failed(null, lasting = true), withTimeout(20_000) { l.load(image(url)) })
        // Every turn is there again.
        for (i in 1..4) assertEquals(PictureLoader.Result.Loaded("next$i"), withTimeout(20_000) { l.load(image("next$i")) })
        assertEquals(broken + listOf("next1", "next2", "next3", "next4"), entered.drop(PictureLoader.HEAVY_HELD))
    }

    /** A loader whose pictures all go to a decoder that can be had or not, and waits at the gate of a picture's name. */
    private inner class Decoder(private val size: Int = PictureLoader.SMALL + 1) {
        @Volatile
        var available = true
        val decoding = ConcurrentHashMap<String, CompletableDeferred<String?>>()
        val fetching = ConcurrentHashMap<String, CompletableDeferred<Unit>>()
        val entered = CopyOnWriteArrayList<String>()
        val asked = CopyOnWriteArrayList<String>()
        val expected = java.util.concurrent.atomic.AtomicInteger()
        val wanted = java.util.concurrent.atomic.AtomicInteger()
        val loader = PictureLoader(
            scope = scope,
            fetch = { _, url ->
                fetched += url
                fetching[url]?.await()
                if (url.startsWith("letter")) Fetched(LETTER_SVG.toByteArray(), PictureRoutes.SVG) else Fetched(ByteArray(size), "image/png")
            },
            decode = { f, k ->
                if (k.url.startsWith("letter")) return@PictureLoader k.url
                entered += k.url
                if (f.asked) asked += k.url
                if (!available) throw PictureFailed(PictureFailure.NO_DECODER)
                val gate = decoding[k.url]
                if (gate == null) k.url else gate.await()
            },
            sizeOf = { 1 },
            classify = PictureErrors::classify,
            maxBytes = 1_000,
            clock = clock::get,
            decoded = { it.contentType == "image/png" },
            available = { available },
            expect = { expected.incrementAndGet() },
            wanted = { wanted.incrementAndGet() },
        )

        fun hold(url: String) = CompletableDeferred<String?>().also { decoding[url] = it }

        fun turn(on: Boolean) {
            available = on
            loader.decoderChanged()
        }
    }

    @Test
    fun lettersComeWhilePicturesWaitForAChild() = runBlocking<Unit> {
        val d = Decoder()
        val gates = (1..20).map { d.hold("p$it") }
        val waiting = (1..20).map { async(Dispatchers.Default) { d.loader.load(key("p$it")) } }
        waitUntil("the queue is full") { d.entered.size == PictureLoader.QUEUED && d.loader.outside == 8 }
        for (i in 1..6) assertEquals(PictureLoader.Result.Loaded("letter$i"), withTimeout(20_000) { d.loader.load(key("letter$i")) })
        gates.forEachIndexed { i, g -> g.complete("p${i + 1}") }
        assertEquals(20, withTimeout(20_000) { waiting.awaitAll() }.filterIsInstance<PictureLoader.Result.Loaded<String>>().size)
    }

    @Test
    fun theQueueIsBounded() = runBlocking<Unit> {
        // By their number.
        val d = Decoder()
        val gates = (1..15).map { d.hold("p$it") }
        val waiting = (1..15).map { async(Dispatchers.Default) { d.loader.load(image("p$it")) } }
        waitUntil("all fetched once") { d.loader.outside == 3 && d.entered.size == PictureLoader.QUEUED }
        gates.forEachIndexed { i, g -> g.complete("p${i + 1}") }
        withTimeout(20_000) { waiting.awaitAll() }
        // Those that waited without their bytes were downloaded again, once.
        assertEquals(15 + 3, d.loader.downloads)
        // By their bytes: four of 7 MiB.
        val large = Decoder(size = 7 shl 20)
        val held = (1..6).map { large.hold("l$it") }
        val more = (1..6).map { async(Dispatchers.Default) { large.loader.load(image("l$it")) } }
        waitUntil("all fetched once") { large.loader.outside == 2 && large.entered.size == 4 }
        held.forEachIndexed { i, g -> g.complete("l${i + 1}") }
        withTimeout(20_000) { more.awaitAll() }
        assertEquals(6 + 2, large.loader.downloads)
    }

    @Test
    fun aScreenFullOfSmallPicturesIsDownloadedOnce() = runBlocking<Unit> {
        val d = Decoder(size = 20_000)
        val gates = (1..60).map { d.hold("p$it") }
        val waiting = (1..60).map { async(Dispatchers.Default) { d.loader.load(key("p$it")) } }
        waitUntil("all wait with their bytes") { d.entered.size == 60 }
        gates.forEachIndexed { i, g -> g.complete("p${i + 1}") }
        withTimeout(20_000) { waiting.awaitAll() }
        assertEquals(60, d.loader.downloads)
    }

    @Test
    fun whoLeftIsNotDecoded() = runBlocking<Unit> {
        val d = Decoder()
        val gates = (1..PictureLoader.QUEUED).map { d.hold("p$it") }
        val waiting = (1..PictureLoader.QUEUED).map { async(Dispatchers.Default) { d.loader.load(image("p$it")) } }
        waitUntil("the queue is full") { d.entered.size == PictureLoader.QUEUED }
        val gone = async(Dispatchers.Default) { d.loader.load(image("gone")) }
        waitUntil("it waits too") { d.loader.outside == 1 }
        gone.cancel()
        gone.join()
        waitUntil("its place is gone too") { d.loader.outside == 0 }
        gates.forEachIndexed { i, g -> g.complete("p${i + 1}") }
        withTimeout(20_000) { waiting.awaitAll() }
        assertEquals(PictureLoader.Result.Loaded("next"), withTimeout(20_000) { d.loader.load(image("next")) })
        assertFalse("gone" in d.entered)
    }

    @Test
    fun anUnavailableDecoderDownloadsNoMessagePicture() = runBlocking<Unit> {
        val d = Decoder()
        d.turn(false)
        assertEquals(PictureLoader.Result.Failed(null, lasting = false), d.loader.load(image("p")))
        assertEquals(0, d.loader.downloads)
        assertEquals(0, d.expected.get())
        // An avatar may be a letter; one that is not is not asked for again and again.
        assertEquals(PictureLoader.Result.Loaded("letter"), d.loader.load(key("letter")))
        assertEquals(PictureLoader.Result.Failed(null, lasting = false), d.loader.load(key("a")))
        clock.set(10_000_000)
        d.loader.load(key("a"))
        assertEquals(2, d.loader.downloads)
        // A tap tries the decoder.
        assertEquals(0, d.wanted.get())
        d.loader.retryNow(image("p"))
        d.loader.load(image("p"))
        assertEquals(1, d.wanted.get())
        assertEquals(2, d.loader.downloads)
    }

    @Test
    fun whenItIsBackThePicturesAreAskedForOnce() = runBlocking<Unit> {
        val d = Decoder()
        val first = (1..PictureLoader.QUEUED).map { d.hold("p$it") }
        val inside = (1..PictureLoader.QUEUED).map { async(Dispatchers.Default) { d.loader.load(image("p$it", server = "s$it")) } }
        waitUntil("the queue is full") { d.entered.size == PictureLoader.QUEUED }
        val outside = async(Dispatchers.Default) { d.loader.load(image("outside")) }
        waitUntil("it waits") { d.loader.outside == 1 }
        // What waits fails with the decoder, without a second download.
        d.turn(false)
        assertEquals(PictureLoader.Result.Failed(null, lasting = false), withTimeout(20_000) { outside.await() })
        assertEquals(PictureLoader.QUEUED + 1, d.loader.downloads)
        first.forEach { it.completeExceptionally(PictureFailed(PictureFailure.NO_DECODER)) }
        withTimeout(20_000) { inside.awaitAll() }.forEach { assertEquals(PictureLoader.Result.Failed(null, lasting = false), it) }
        d.decoding.clear()
        val before = d.loader.changes.value
        d.turn(true)
        assertEquals("once, for every account", before + 1, d.loader.changes.value)
        d.turn(true)
        assertEquals(before + 1, d.loader.changes.value)
        assertEquals(PictureLoader.Result.Loaded("outside"), d.loader.load(image("outside")))
        for (i in 1..PictureLoader.QUEUED) assertEquals(PictureLoader.Result.Loaded("p$i"), d.loader.load(image("p$i", server = "s$i")))
    }

    @Test
    fun aFailureWrittenAfterTheDecoderIsBackIsForgottenToo() = runBlocking<Unit> {
        val d = Decoder()
        val gate = d.hold("p")
        val p = async(Dispatchers.Default) { d.loader.load(image("p")) }
        waitUntil("inside") { d.entered.size == 1 }
        d.turn(false)
        d.turn(true)
        val before = d.loader.changes.value
        d.decoding.clear()
        gate.completeExceptionally(PictureFailed(PictureFailure.NO_DECODER))
        withTimeout(20_000) { p.await() }
        waitUntil("told") { d.loader.changes.value == before + 1 }
        assertEquals(PictureLoader.Result.Loaded("p"), withTimeout(20_000) { d.loader.load(image("p")) })
    }

    @Test
    fun aRestingPictureWaitsForATapNotForTheNetwork() = runBlocking<Unit> {
        val d = Decoder()
        d.hold("p").completeExceptionally(PictureFailed(PictureFailure.RESTING, "file 1"))
        // Shown and spoken like a failure that may pass.
        assertEquals(PictureLoader.Result.Failed(null, lasting = false), d.loader.load(image("p")))
        d.loader.retry("s1")
        d.turn(false)
        d.turn(true)
        d.loader.restEnded("file 2")
        d.loader.load(image("p"))
        assertEquals(1, d.loader.downloads)
        // Each tap is one try that says so.
        d.loader.retryNow(image("p"))
        d.loader.load(image("p"))
        assertEquals(listOf("p"), d.asked.toList())
        assertEquals(2, d.loader.downloads)
        // Its rest is over: asked again by itself, not as a tap.
        d.decoding.clear()
        val before = d.loader.changes.value
        d.loader.restEnded("file 1")
        assertEquals(before + 1, d.loader.changes.value)
        assertEquals(PictureLoader.Result.Loaded("p"), d.loader.load(image("p")))
        assertEquals(listOf("p"), d.asked.toList())
    }

    /** A tap is for one run of the picture, not for one try to get there. */
    @Test
    fun aTapHoldsUntilThePictureWasRunForIt() = runBlocking<Unit> {
        val d = Decoder()
        d.hold("p").completeExceptionally(PictureFailed(PictureFailure.RESTING, "file 1"))
        d.loader.load(image("p"))
        d.loader.retryNow(image("p"))
        // No decoder at that moment.
        d.turn(false)
        d.loader.load(image("p"))
        d.turn(true)
        // Then its view asks anew while the download runs.
        d.fetching["p"] = CompletableDeferred()
        val left = async(Dispatchers.Default) { d.loader.load(image("p")) }
        waitUntil("its download runs") { d.loader.downloads == 2 }
        left.cancel()
        left.join()
        d.fetching.clear()
        assertEquals(emptyList<String>(), d.asked.toList())
        d.loader.load(image("p"))
        assertEquals(listOf("p"), d.asked.toList())
        // That run was it.
        d.loader.restEnded("file 1")
        d.loader.load(image("p"))
        assertEquals(listOf("p"), d.asked.toList())
        assertEquals(3, d.entered.size)
    }

    @Test
    fun aMessagesPictureStartsTheDecoderBesideItsDownload() = runBlocking<Unit> {
        val d = Decoder()
        d.loader.load(key("a"))
        assertEquals(0, d.expected.get())
        val gate = CompletableDeferred<Unit>().also { d.fetching["p"] = it }
        val p = async(Dispatchers.Default) { d.loader.load(image("p")) }
        waitUntil("its download runs") { "p" in fetched }
        assertEquals("before the download is done", 1, d.expected.get())
        gate.complete(Unit)
        withTimeout(20_000) { p.await() }
        assertEquals(1, d.expected.get())
        // From the cache: nothing to start.
        d.loader.load(image("p"))
        assertEquals(1, d.expected.get())
    }

    @Test
    fun aPictureOverTheFacadesLimitIsLastingAndAPassingFailureIsNot() = runBlocking<Unit> {
        val l = loader()
        // `fetch_asset` answers `Unsupported` above 8 MiB.
        answers["/file-upload/huge.png"] = FfiException.Unsupported("larger than 8 MiB")
        answers["/file-upload/net.png"] = FfiException.Network("x")
        assertEquals(PictureLoader.Result.Failed(null, lasting = true), l.load(image("/file-upload/huge.png")))
        assertEquals(PictureLoader.Result.Failed(null, lasting = false), l.load(image("/file-upload/net.png")))
        // Asked again (a view coming back): the same answer, no second download of 8 MiB.
        assertEquals(PictureLoader.Result.Failed(null, lasting = true), l.load(image("/file-upload/huge.png")))
        assertEquals(2, l.downloads)
    }

    @Test
    fun anAvatarNoticeLeavesMessagePicturesAloneAndASignOutDropsThem() = runBlocking<Unit> {
        val l = loader()
        l.load(image("https://chat.example.com/avatar/bob")).image()
        l.invalidate("s1", username = "bob", userId = null, rid = null)
        assertTrue(l.cached(image("https://chat.example.com/avatar/bob")) != null)
        l.load(image("/file-upload/x.png", server = "s2")).image()
        l.dropAccount("s1")
        assertNull(l.cached(image("https://chat.example.com/avatar/bob")))
        assertTrue("another account's stay", l.cached(image("/file-upload/x.png", server = "s2")) != null)
    }

    @Test
    fun anSvgIsNeverHandedToADecoder() {
        assertEquals(PictureRoute.SVG, PictureRoutes.of("image/svg+xml"))
        assertEquals(PictureRoute.RASTER, PictureRoutes.of("image/png"))
        assertEquals(PictureRoute.RASTER, PictureRoutes.of("image/jpeg"))
        // Unknown (invalid or too long a type): only the raster decoder, which cannot render SVG.
        assertEquals(PictureRoute.RASTER, PictureRoutes.of(null))
        assertEquals(PictureRoute.NOT_IMAGE, PictureRoutes.of("text/html"))
        assertEquals(PictureRoute.NOT_IMAGE, PictureRoutes.of("application/pdf"))
        // The facade gives it in lower case without parameters: compared exactly.
        assertEquals(PictureRoute.RASTER, PictureRoutes.of("image/svg+xml-compressed"))
    }

    @Test
    fun aDecodeSeesTheContentTypeAndThePicturesKind() = runBlocking<Unit> {
        val seen = CopyOnWriteArrayList<String>()
        val l = PictureLoader(
            scope = scope,
            fetch = { _, url -> Fetched(url.toByteArray(), if (url.endsWith(".svg")) "image/svg+xml" else "image/png") },
            decode = { f, k ->
                seen += "${f.contentType} ${k.kind}"
                Image(10, k.sizePx, String(f.bytes))
            },
            sizeOf = { it.bytes },
            classify = PictureErrors::classify,
            maxBytes = 1_000,
            clock = clock::get,
        )
        l.load(image("/file-upload/x.svg"))
        l.load(key("/avatar/bob"))
        assertEquals(listOf("image/svg+xml IMAGE", "image/png AVATAR"), seen.toList())
    }

    @Test
    fun aPictureAndroidCannotDecodeIsTheFileNotARetry() = runBlocking<Unit> {
        val l = PictureLoader(
            scope = scope,
            fetch = { _, url -> Fetched(url.toByteArray(), "image/png") },
            decode = { f, _ -> PictureDecoding.image(f, "file") { null } },
            sizeOf = { 1 },
            classify = PictureErrors::classify,
            maxBytes = 1_000,
            clock = clock::get,
        )
        val k = PictureLoader.Key("s1", "/file-upload/12000x120.png", 120, PictureKind.IMAGE)
        assertEquals(PictureLoader.Result.Loaded("file"), l.load(k))
        assertEquals(PictureLoader.Result.Loaded("file"), l.load(k))
        assertEquals(1, l.downloads)
        // A raster that decodes is itself; an SVG never reaches the decoder.
        assertEquals("pic", PictureDecoding.image(Fetched(ByteArray(0), "image/png"), "file") { "pic" })
        assertEquals("file", PictureDecoding.image(Fetched(ByteArray(0), "image/svg+xml"), "file") { throw AssertionError("decoded") })
    }

    @Test
    fun aDecodeThatRunsOutOfMemoryNeverEndsTheProcess() = runBlocking<Unit> {
        // A message's picture: shown as the file it is.
        assertEquals("file", PictureDecoding.image(Fetched(ByteArray(0), "image/png"), "file") { throw OutOfMemoryError("pixels") })
        // Any other decode: a lasting failure, and the loader goes on.
        val l = PictureLoader(
            scope = scope,
            fetch = { _, url -> Fetched(url.toByteArray(), "image/png") },
            decode = { f, _ -> if (String(f.bytes) == "huge") throw OutOfMemoryError("pixels") else String(f.bytes) },
            sizeOf = { 1 },
            classify = PictureErrors::classify,
            maxBytes = 1_000,
            clock = clock::get,
        )
        val failed = l.load(PictureLoader.Key("s1", "huge", 120)) as PictureLoader.Result.Failed
        assertTrue(failed.lasting)
        assertEquals(PictureLoader.Result.Loaded("small"), l.load(PictureLoader.Key("s1", "small", 120)))
    }

    @Test
    fun trimmingDropsTheLeastRecentlyUsedFirst() = runBlocking<Unit> {
        val l = loader()
        for (u in listOf("/a", "/b", "/c")) l.load(key(u))
        l.load(key("/a"))
        assertEquals(300L, l.bytes)
        l.trimTo(150)
        assertEquals(100L, l.bytes)
        assertTrue(l.cached(key("/a")) != null)
        l.trimTo(0)
        assertEquals(0L, l.bytes)
        // What was trimmed loads again when it is shown again.
        l.load(key("/b"))
        assertEquals(4, l.downloads)
    }

    /** Of the sizes real ones have: an avatar 52 KB, a message's picture 1 MB. */
    private fun sized() = PictureLoader(
        scope = scope,
        fetch = { serverId, url ->
            gates[url]?.await()
            Fetched("$serverId|$url".toByteArray(), null)
        },
        decode = { f, k -> Image(if (k.kind == PictureKind.AVATAR) 52_000 else 1_000_000, k.sizePx, String(f.bytes)) },
        sizeOf = { it.bytes },
        classify = PictureErrors::classify,
        maxBytes = 64L shl 20,
        clock = clock::get,
    )

    @Test
    fun hiddenScreensKeepTheFacesAndNoMessagePicture() = runBlocking<Unit> {
        val l = sized()
        for (i in 1..10) l.load(key("/avatar/u$i"))
        // Later than the faces, and more than what is kept: they push no face out.
        for (i in 1..9) l.load(image("/file-upload/$i.png"))
        l.load(image("rustket-e2e:/file-upload/sealed.png"))
        l.hidden()
        for (i in 1..10) assertTrue("face $i", l.cached(key("/avatar/u$i")) != null)
        for (i in 1..9) assertNull(l.cached(image("/file-upload/$i.png")))
        assertNull("of an encrypted room", l.cached(image("rustket-e2e:/file-upload/sealed.png")))
        assertEquals(520_000L, l.bytes)
        // Back on the screen: a face needs no download, a picture is kept again.
        l.shown()
        val before = l.downloads
        l.load(key("/avatar/u1")).image()
        assertEquals(before, l.downloads)
        l.load(image("/file-upload/1.png")).image()
        assertTrue(l.cached(image("/file-upload/1.png")) != null)
        // The system asks for memory.
        l.trimTo(0)
        assertEquals(0L, l.bytes)
        assertNull(l.cached(key("/avatar/u1")))
    }

    @Test
    fun theFacesOfAllAccountsShareOneBound() = runBlocking<Unit> {
        val l = sized()
        for (s in 1..10) for (i in 1..40) l.load(key("/avatar/u$i", server = "s$s"))
        assertTrue(l.bytes > PictureLoader.HIDDEN_BYTES)
        l.hidden()
        assertTrue("${l.bytes}", l.bytes in PictureLoader.HIDDEN_BYTES - 52_000..PictureLoader.HIDDEN_BYTES)
        // Those seen last stay.
        assertTrue(l.cached(key("/avatar/u40", server = "s10")) != null)
        assertNull(l.cached(key("/avatar/u1", server = "s1")))
        // One that comes while they are hidden takes the place of another.
        l.load(key("/avatar/late", server = "s1")).image()
        assertTrue("${l.bytes}", l.bytes <= PictureLoader.HIDDEN_BYTES)
        assertTrue(l.cached(key("/avatar/late", server = "s1")) != null)
        // A sign-out leaves nothing of its account, hidden or not.
        l.dropAccount("s10")
        for (i in 1..40) assertNull(l.cached(key("/avatar/u$i", server = "s10")))
        for (s in 1..9) l.dropAccount("s$s")
        assertEquals(0L, l.bytes)
    }

    @Test
    fun aPictureThatComesWhileTheScreensAreHiddenIsNotKept() = runBlocking<Unit> {
        val l = sized()
        val gate = CompletableDeferred<Unit>()
        gates["/file-upload/slow.png"] = gate
        val waiting = async(Dispatchers.Default, CoroutineStart.UNDISPATCHED) { l.load(image("/file-upload/slow.png")) }
        waitUntil("the download started") { l.downloads == 1 }
        l.hidden()
        gate.complete(Unit)
        // Whoever waits still gets it.
        waiting.await().image()
        assertNull(l.cached(image("/file-upload/slow.png")))
        assertEquals(0L, l.bytes)
    }
}
