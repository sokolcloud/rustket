package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.waitUntil
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/** The search's pause in typing: only what stands when typing stops is sent; closing sends "" at once. */
class SearchTest {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val sent = CopyOnWriteArrayList<String>()

    @After
    fun stop() = scope.cancel()

    @Test
    fun keystrokesWithinThePauseSendOnlyTheLast() = runBlocking<Unit> {
        val sender = FilterSender(scope, pauseMs = 300) { sent += it }
        sender.typed("g")
        sender.typed("ge")
        sender.typed("gen")
        sender.sent.await("the filter sent") { it == "gen" }
        // A fixed wait only bounds the window in which nothing else may be sent.
        Thread.sleep(400)
        assertEquals(listOf("gen"), sent.toList())
    }

    @Test
    fun nothingIsSentBeforeThePause() = runBlocking<Unit> {
        val sender = FilterSender(scope, pauseMs = 2_000) { sent += it }
        sender.typed("abc")
        Thread.sleep(300)
        assertEquals(emptyList<String>(), sent.toList())
        sender.sent.await("sent after the pause") { it == "abc" }
    }

    @Test
    fun closingSendsTheEmptyFilterAtOnceAndDropsAPendingOne() = runBlocking<Unit> {
        val sender = FilterSender(scope, pauseMs = 200) { sent += it }
        sender.typed("abc")
        sender.now("")
        sender.sent.await("the empty filter sent") { it == "" }
        assertEquals(listOf(""), sent.toList())
        Thread.sleep(400)
        assertEquals(listOf(""), sent.toList())
        assertEquals("", sender.sent.value)
    }

    @Test
    fun theCoreIsCalledOffTheCallersThreadInOrder() = runBlocking<Unit> {
        val caller = Thread.currentThread()
        val threads = CopyOnWriteArrayList<Thread>()
        val sender = FilterSender(scope, pauseMs = 50) {
            threads += Thread.currentThread()
            sent += it
        }
        sender.now("a")
        sender.now("b")
        sender.now("")
        waitUntil("all sent") { sent.size == 3 }
        assertEquals(listOf("a", "b", ""), sent.toList())
        assertTrue(threads.none { it === caller })
    }

    @Test
    fun theSearchAsksForTheTrimmedQuery() {
        assertEquals("gen", SearchState("  gen ").filter)
        assertEquals("", SearchState("   ").filter)
    }
}
