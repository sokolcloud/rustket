package io.github.sokolcloud.rustket

import com.google.android.gms.tasks.Task
import java.io.IOException
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException
import kotlinx.coroutines.suspendCancellableCoroutine

/** A Play services task's result, without a coroutines adapter library. */
suspend fun <T> Task<T>.await(): T = suspendCancellableCoroutine { cont ->
    // On the thread that completes it: the coroutine goes on in its own dispatcher anyway.
    addOnCompleteListener(Runnable::run) { task ->
        val error = task.exception
        when {
            error != null -> cont.resumeWithException(error)
            // An ordinary failure, not a cancellation of the caller: what waits goes on.
            task.isCanceled -> cont.resumeWithException(IOException("task cancelled"))
            else -> cont.resume(task.result)
        }
    }
}
