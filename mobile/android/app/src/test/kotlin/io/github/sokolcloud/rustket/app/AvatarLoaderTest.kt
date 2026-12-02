package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.waitUntil
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.cancel
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** The avatar loader with a fake download and decode: bounded, shared, cancelled, not hammered. */
class AvatarLoaderTest {
    private class Image(val bytes: Int, val sizePx: Int, val from: String)

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val clock = AtomicLong(0)

    /** Each download waits for its gate when one is set for its URL, then answers [answers] or the URL's bytes. */
    private val gates = ConcurrentHashMap<String, CompletableDeferred<Unit>>()
    private val answers = ConcurrentHashMap<String, Throwable>()
    private val fetched = CopyOnWriteArrayList<String>()
    private val cancelled = CopyOnWriteArrayList<String>()

    private fun loader(maxBytes: Long = 1_000) = AvatarLoader(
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
            "$serverId|$url".toByteArray()
        },
        decode = { bytes, px -> if (String(bytes).endsWith(".svg")) null else Image(100, px, String(bytes)) },
        sizeOf = { it.bytes },
        classify = AvatarErrors::classify,
        maxBytes = maxBytes,
        clock = clock::get,
    )

    @After
    fun stop() = scope.cancel()

    private fun key(url: String, server: String = "s1", px: Int = 120) = AvatarLoader.Key(server, url, px)

    private fun AvatarLoader.Result<Image>.image(): Image = (this as AvatarLoader.Result.Loaded).image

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
        assertTrue(results.all { it is AvatarLoader.Result.Loaded })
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
        val a = async(Dispatchers.Default) { l.load(key("/avatar/room/slow")) }
        val b = async(Dispatchers.Default) { l.load(key("/avatar/room/slow")) }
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
        val first = l.load(key("/avatar/x")) as AvatarLoader.Result.Failed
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
        assertEquals(15_000L, (l.load(key("/avatar/x")) as AvatarLoader.Result.Failed).retryAtMs)
        clock.set(15_000)
        assertEquals(15_000L + 30_000L, (l.load(key("/avatar/x")) as AvatarLoader.Result.Failed).retryAtMs)
        assertEquals(600_000L, AvatarLoader.defaultRetryDelay(AvatarFailure.TRANSIENT, 20))
        // An image Android cannot decode (an SVG letter avatar): an hour.
        assertEquals(15_000L + 3_600_000L, (l.load(key("/avatar/bob.svg")) as AvatarLoader.Result.Failed).retryAtMs)
        answers["/avatar/big"] = FfiException.Unsupported("too large")
        assertEquals(15_000L + 3_600_000L, (l.load(key("/avatar/big")) as AvatarLoader.Result.Failed).retryAtMs)
        // Signed out: never by itself.
        answers["/avatar/gone"] = FfiException.NotSignedIn()
        assertNull((l.load(key("/avatar/gone")) as AvatarLoader.Result.Failed).retryAtMs)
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
        assertTrue(withTimeout(5_000) { waiting.await() } is AvatarLoader.Result.Failed)
        assertNull(l.cached(key("/avatar/slow")))
    }

    @Test
    fun aDownloadThatEndsAfterItsAccountSignedOutIsNotKept() = runBlocking<Unit> {
        // The download does not stop at once (it is past its cancellation point).
        val l = AvatarLoader(
            scope = scope,
            fetch = { _, url ->
                Thread.sleep(200) // not cancellable
                url.toByteArray()
            },
            decode = { bytes, px -> Image(10, px, String(bytes)) },
            sizeOf = { it.bytes },
            classify = AvatarErrors::classify,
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
        val l = AvatarLoader(
            scope = scope,
            fetch = { _, url -> url.toByteArray() },
            decode = { bytes, px ->
                decoding.countDown()
                release.await()
                Image(10, px, String(bytes))
            },
            sizeOf = { it.bytes },
            classify = AvatarErrors::classify,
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
        assertTrue(l.load(key("/avatar/bob.svg")) is AvatarLoader.Result.Failed)
        assertTrue(l.load(key("/avatar/net", server = "s2")) is AvatarLoader.Result.Failed)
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
        assertEquals(AvatarFailure.TRANSIENT, AvatarErrors.classify(FfiException.Network("x")))
        assertEquals(AvatarFailure.TRANSIENT, AvatarErrors.classify(FfiException.Server("x")))
        assertEquals(AvatarFailure.FINAL, AvatarErrors.classify(FfiException.NotSignedIn()))
        assertEquals(AvatarFailure.FINAL, AvatarErrors.classify(AppCore.AccountGone()))
        assertEquals(AvatarFailure.LASTING, AvatarErrors.classify(FfiException.InvalidArgument("x")))
        assertEquals(AvatarFailure.LASTING, AvatarErrors.classify(FfiException.Unsupported("x")))
    }
}
