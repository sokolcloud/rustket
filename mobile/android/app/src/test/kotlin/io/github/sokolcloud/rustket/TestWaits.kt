package io.github.sokolcloud.rustket

import com.sun.jna.Library
import com.sun.jna.Native
import com.sun.jna.NativeLong
import com.sun.jna.Pointer
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.job
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeoutOrNull

/** How long a test waits for a condition before it fails. */
const val WAIT_MS = 10_000L

/** The first value of this flow that matches [predicate]; fails after [timeoutMs]. */
suspend fun <T> StateFlow<T>.await(
    what: String,
    timeoutMs: Long = WAIT_MS,
    predicate: (T) -> Boolean,
): T {
    // Boxed, so that a matching null (a nullable flow) is not taken for the timeout.
    class Found<V>(val value: V)
    val found = withTimeoutOrNull(timeoutMs) { Found(first(predicate)) }
        ?: throw AssertionError("timed out after $timeoutMs ms waiting for $what; last value: $value")
    return found.value
}

/** Polls [condition] until it holds; fails after [timeoutMs]. */
fun waitUntil(what: String, timeoutMs: Long = WAIT_MS, condition: () -> Boolean) {
    val deadline = System.nanoTime() + timeoutMs * 1_000_000
    while (!condition()) {
        if (System.nanoTime() > deadline) throw AssertionError("timed out after $timeoutMs ms waiting for $what")
        Thread.sleep(5)
    }
}

/**
 * Cancels this scope and waits until its tasks have ended, so that none of them still writes or
 * deletes in the test's directory when that is deleted (`deleteRecursively` throws on a directory
 * that goes under its walk). A scope inside this one is waited for only when its job is a child of
 * this one's (`SupervisorJob(scope.coroutineContext.job)`).
 */
fun CoroutineScope.cancelAndAwait(timeoutMs: Long = WAIT_MS) = runBlocking {
    withTimeoutOrNull(timeoutMs) { this@cancelAndAwait.coroutineContext.job.cancelAndJoin() }
        ?: throw AssertionError("timed out after $timeoutMs ms waiting for the test's tasks to end")
}

/** Expects [block] to throw a [T]; returns it. */
inline fun <reified T : Throwable> expectThrows(what: String, block: () -> Unit): T {
    try {
        block()
    } catch (e: Throwable) {
        if (e is T) return e
        throw AssertionError("$what: expected ${T::class.simpleName}, got $e", e)
    }
    throw AssertionError("$what: expected ${T::class.simpleName}, nothing was thrown")
}

private interface CLib : Library {
    fun pthread_self(): Pointer

    fun pthread_getname_np(thread: Pointer, name: ByteArray, len: NativeLong): Int
}

private val libc: CLib? by lazy {
    val os = System.getProperty("os.name").orEmpty().lowercase()
    if (os.contains("linux") || os.contains("mac")) Native.load("c", CLib::class.java) else null
}

/** Whether [nativeThreadName] can read names here: decided by the operating system only. */
val nativeThreadNamesSupported: Boolean get() = libc != null

/**
 * The calling thread's name as the OS knows it (`pthread_getname_np` through JNA; pthread_t
 * is pointer-sized on Linux and macOS); null on other systems. A failing call throws.
 */
fun nativeThreadName(): String? {
    val c = libc ?: return null
    val buffer = ByteArray(64)
    val rc = c.pthread_getname_np(c.pthread_self(), buffer, NativeLong(buffer.size.toLong()))
    check(rc == 0) { "pthread_getname_np failed: $rc" }
    return Native.toString(buffer)
}
