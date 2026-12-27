package io.github.sokolcloud.rustket.ui

import androidx.compose.runtime.AbstractApplier
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Composition
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshots.Snapshot
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleObserver
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.compose.LocalLifecycleOwner
import io.github.sokolcloud.rustket.app.DownloadState
import io.github.sokolcloud.rustket.app.LocalFile
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import kotlinx.coroutines.yield
import org.junit.Assert.assertEquals
import org.junit.Test

/** [downloadState] composed without a screen. */
class DownloadStateTest {
    private object Nothing : AbstractApplier<Unit>(Unit) {
        override fun insertTopDown(index: Int, instance: Unit) = Unit
        override fun insertBottomUp(index: Int, instance: Unit) = Unit
        override fun remove(index: Int, count: Int) = Unit
        override fun move(from: Int, to: Int, count: Int) = Unit
        override fun onClear() = Unit
    }

    /** Never started: only what a composition itself reads counts here. */
    private object Stopped : LifecycleOwner {
        override val lifecycle = object : Lifecycle() {
            override val currentState = State.DESTROYED
            override fun addObserver(observer: LifecycleObserver) = Unit
            override fun removeObserver(observer: LifecycleObserver) = Unit
        }
    }

    /** The first look at the next picture is at its own download, not at the finished one before it. */
    @Test
    fun theNextFileNeverHasTheStateOfTheLast() = runBlocking<Unit> {
        val done = DownloadState.Done(LocalFile("/a", "image/png", 1))
        val flows = mapOf("a" to MutableStateFlow<DownloadState>(done), "b" to MutableStateFlow(DownloadState.Running(0, null)))
        var shown by mutableStateOf("a")
        val seen = mutableListOf<Pair<String, DownloadState>>()
        val clock = BroadcastFrameClock()
        val recomposer = Recomposer(coroutineContext + clock)
        val running = launch(clock, start = CoroutineStart.UNDISPATCHED) { recomposer.runRecomposeAndApplyChanges() }
        val composition = Composition(Nothing, recomposer)
        composition.setContent {
            CompositionLocalProvider(LocalLifecycleOwner provides Stopped) {
                val url = shown
                val flow = remember(url) { flows.getValue(url) }
                seen += url to downloadState(flow).value
            }
        }
        assertEquals(listOf("a" to done), seen.toList())
        shown = "b"
        Snapshot.sendApplyNotifications()
        withTimeout(10_000) {
            while (seen.size < 2) {
                clock.sendFrame(0)
                yield()
            }
        }
        assertEquals("b" to DownloadState.Running(0, null), seen[1])
        composition.dispose()
        recomposer.cancel()
        running.join()
    }
}
