package io.github.sokolcloud.rustket.ui

import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Composition
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshots.Snapshot
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.LifecycleRegistry
import androidx.lifecycle.compose.LocalLifecycleOwner
import io.github.sokolcloud.rustket.app.FindState
import io.github.sokolcloud.rustket.app.OpenPick
import io.github.sokolcloud.rustket.app.PickRooms
import io.github.sokolcloud.rustket.app.RoomListView
import io.github.sokolcloud.rustket.app.RoomPicker
import io.github.sokolcloud.rustket.app.Shared
import io.github.sokolcloud.rustket.app.TimedSnapshot
import io.github.sokolcloud.rustket.ffi.Abilities
import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.AccountSnapshot
import io.github.sokolcloud.rustket.ffi.Connection
import io.github.sokolcloud.rustket.ffi.Encryption
import io.github.sokolcloud.rustket.ffi.PushState
import io.github.sokolcloud.rustket.ffi.PushStatus
import io.github.sokolcloud.rustket.ffi.SyncStatus
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import kotlinx.coroutines.yield
import org.junit.Assert.assertEquals
import org.junit.Test

/** [pickerState] composed without a screen. */
class PickerStateTest {
    /** Its flows are not collected any more: only what a composition starts from is seen. */
    private object Ended : LifecycleOwner {
        override val lifecycle: Lifecycle = LifecycleRegistry.createUnsafe(this).apply {
            currentState = Lifecycle.State.CREATED
            currentState = Lifecycle.State.DESTROYED
        }
    }

    private fun picker(scope: CoroutineScope, serverId: String, typed: String, connection: Connection) = RoomPicker(
        OpenPick.share(serverId, listOf("S", "T"), Shared("x", emptyList())),
        scope,
        20,
        { throw AssertionError("nothing is asked") },
        {},
        MutableStateFlow(RoomListView(0uL, "", emptyList(), 0)),
        MutableStateFlow(
            TimedSnapshot(
                AccountSnapshot(1u, serverId, AccountPhase.SignedIn, connection, SyncStatus.Idle, null, null, Abilities(false, false, false, false, false), null, Encryption.Off, push = PushState(PushStatus.NO_TOKEN, null)),
                0,
            ),
        ),
        typed,
    )

    @Test
    fun anotherWorkspacesPageNeverShowsWhatTheLastOneFound() = runBlocking<Unit> {
        val scope = CoroutineScope(Dispatchers.Default)
        val first = picker(scope, "S", "", Connection.Offline)
        val second = picker(scope, "T", "", Connection.Online)
        assertEquals(PickRooms.Asked, second.rooms.value)
        var now by mutableStateOf(first)
        val seen = mutableListOf<Pair<RoomPicker, Pair<FindState, PickRooms>>>()
        val clock = BroadcastFrameClock()
        val recomposer = Recomposer(coroutineContext + clock)
        val running = launch(clock, start = CoroutineStart.UNDISPATCHED) { recomposer.runRecomposeAndApplyChanges() }
        val composition = Composition(NoNodes, recomposer)
        composition.setContent {
            CompositionLocalProvider(LocalLifecycleOwner provides Ended) {
                val m = now
                seen += m to pickerState(m)
            }
        }
        now = second
        Snapshot.sendApplyNotifications()
        withTimeout(10_000) {
            while (seen.last().first !== second) {
                clock.sendFrame(0)
                yield()
            }
        }
        composition.dispose()
        recomposer.cancel()
        running.join()
        for ((m, state) in seen) assertEquals(m.search.state.value to m.rooms.value, state)
        assertEquals(listOf(first, second), seen.map { it.first }.distinct())
    }
}
