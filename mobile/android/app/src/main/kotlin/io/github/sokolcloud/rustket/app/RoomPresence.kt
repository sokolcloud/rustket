package io.github.sokolcloud.rustket.app

/**
 * Whether the room screen is on screen, from what the screen knows: the activity is resumed
 * (not in the background, the screen on, no other activity over it), its window has the focus
 * (no notification shade, no other window in front, no menu or dialog of the app over it,
 * not the unfocused half of a split screen, as the desktop counts a room only in the focused
 * window), and no dialog of the app covers it. [gone] when the screen leaves the composition.
 * Each change goes to [screen] (`RoomSession.screen`). Main thread.
 */
class RoomPresence(
    private val screen: (Boolean) -> Unit,
    private var covered: Boolean,
) {
    private var resumed = false
    private var focused = false

    fun resumed(value: Boolean) {
        resumed = value
        push()
    }

    fun focused(value: Boolean) {
        if (focused == value) return
        focused = value
        push()
    }

    fun covered(value: Boolean) {
        if (covered == value) return
        covered = value
        push()
    }

    fun gone() {
        resumed = false
        screen(false)
    }

    private fun push() = screen(resumed && focused && !covered)
}
