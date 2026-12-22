package io.github.sokolcloud.rustket.app

import androidx.navigationevent.DirectNavigationEventInput
import androidx.navigationevent.NavigationEvent
import androidx.navigationevent.NavigationEventDispatcher
import org.junit.Test

class BackGestureTest {
    /**
     * A finger beside an open menu closes it, and the system goes on reporting the back gesture that the same
     * finger has begun to the menu's input. Before navigationevent 1.2.0 that threw, and the app was gone.
     * Only the library's part: the menu and the system's gesture need a device.
     */
    @Test
    fun anInputRemovedInMidGestureIgnoresTheRest() {
        val dispatcher = NavigationEventDispatcher()
        val input = DirectNavigationEventInput()
        dispatcher.addInput(input)
        input.backStarted(NavigationEvent())
        dispatcher.removeInput(input)
        input.backProgressed(NavigationEvent(progress = 0.5f))
        input.backCancelled()
        input.backCompleted()
    }
}
