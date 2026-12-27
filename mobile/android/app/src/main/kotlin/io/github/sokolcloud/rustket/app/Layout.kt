package io.github.sokolcloud.rustket.app

import kotlin.math.roundToInt

/**
 * How the window is used (mobile/android/README.md, "Window sizes"): whether the top bar shows
 * while the keyboard is up, one pane or the room list beside the screen, the list pane's width,
 * the shared content widths and the side padding that centres content in them. Inputs are the
 * window's size and the keyboard's height in dp, never a size of the content, so that what these
 * rules change on screen never feeds back into them.
 */
object LayoutRules {
    /** Below this height left above the keyboard (dp) a top bar without a field gives way. */
    const val SHORT_LEFT_DP = 240

    /** The least window width (dp) for two panes. */
    const val TWO_PANES_WIDTH_DP = 840

    /** The least window height (dp) for two panes: a phone in landscape stays one pane. */
    const val TWO_PANES_HEIGHT_DP = 480

    /** The list pane: [LIST_PANE_SHARE] of the window, between these (dp). */
    const val LIST_PANE_MIN_DP = 320
    const val LIST_PANE_MAX_DP = 400
    const val LIST_PANE_SHARE = 0.36

    /** Forms (sign-in, settings, profile): their column's most width (dp). */
    const val FORM_DP = 560

    /** Lists (the room list, threads, details, members, files, search results, the directory). */
    const val LIST_DP = 720

    /** The chat (timeline, composer, suggestions, typing line, unread bar). */
    const val CHAT_DP = 840

    /** About one message row (dp): the timeline keeps it before an optional line is shown. */
    const val MESSAGE_ROW_DP = 48

    /**
     * Whether the bar of [screen] holds the screen's text field (the room list's search while
     * [listSearch], the message search, search everywhere): such a bar never gives way.
     */
    fun barHoldsInput(screen: Screen, listSearch: Boolean): Boolean = when (screen) {
        is Screen.Home -> listSearch
        is Screen.Search, is Screen.SearchAll, is Screen.Pick -> true
        else -> false
    }

    /**
     * Whether the top bar of [screen] is shown in a window [windowHeightDp] tall with a keyboard
     * [keyboardDp] tall (0 when closed): hidden only while the keyboard is up and less than
     * [SHORT_LEFT_DP] is left above it, and never a bar that holds a field. Back closes the
     * keyboard, and the bar returns.
     */
    fun topBarShown(screen: Screen, windowHeightDp: Int, keyboardDp: Int, listSearch: Boolean): Boolean {
        if (keyboardDp <= 0 || barHoldsInput(screen, listSearch)) return true
        return windowHeightDp - keyboardDp >= SHORT_LEFT_DP
    }

    /**
     * Whether [screen] belongs beside the room list: the list itself, "Opening…" (a found row
     * opens there, the list's search stays in view), a room and what opens over a room.
     */
    fun besideList(screen: Screen): Boolean = when (screen) {
        is Screen.Home, is Screen.Opening, is Screen.Room, is Screen.Thread, is Screen.ThreadList, is Screen.Search, is Screen.Panel -> true
        else -> false
    }

    /** Whether a window [widthDp] by [heightDp] shows the room list beside [screen]. */
    fun twoPanes(widthDp: Int, heightDp: Int, screen: Screen): Boolean =
        widthDp >= TWO_PANES_WIDTH_DP && heightDp >= TWO_PANES_HEIGHT_DP && besideList(screen)

    /** The list pane's width (dp) in a window [windowWidthDp] wide. */
    fun listPaneDp(windowWidthDp: Int): Int =
        (windowWidthDp * LIST_PANE_SHARE).roundToInt().coerceIn(LIST_PANE_MIN_DP, LIST_PANE_MAX_DP)

    /** The room's top bar (dp) without its title's text: Back, the avatar, three actions and the gaps. */
    const val ROOM_BAR_DP = 260

    /** The width (dp, at the usual font) the room's name keeps in its bar: about a dozen characters. */
    const val ROOM_NAME_DP = 96

    /** The width (dp) [screen] has in a window [widthDp] by [heightDp]: the window's, less the list beside it. */
    fun screenPaneDp(widthDp: Int, heightDp: Int, screen: Screen): Int =
        if (twoPanes(widthDp, heightDp, screen)) widthDp - listPaneDp(widthDp) else widthDp

    /**
     * Whether the room's top bar has room for "Video call" beside search and threads in a pane
     * [paneDp] wide: the name keeps [ROOM_NAME_DP], more at a larger font. Where it has not, the
     * room's details have the entry.
     */
    fun callInBar(paneDp: Int, fontScale: Float): Boolean = paneDp - ROOM_BAR_DP >= ROOM_NAME_DP * maxOf(1f, fontScale)

    /**
     * Whether the room list is on screen: [screen] is the list (one pane), or the window shows
     * two panes ([twoPanes]) and the list is their start pane. The list's sheets, its "+" button
     * and its search bar follow this, not "the screen is the list".
     */
    fun listVisible(screen: Screen, twoPanes: Boolean): Boolean =
        screen is Screen.Home || (twoPanes && besideList(screen))

    /**
     * The room whose row the list marks as open: the room of [screen] (or the room it is over)
     * while the list is beside it; none in one pane.
     */
    fun selectedRoom(screen: Screen, twoPanes: Boolean): String? {
        if (!twoPanes) return null
        return when (screen) {
            is Screen.Room -> screen.rid
            is Screen.Thread -> screen.rid
            is Screen.ThreadList -> screen.rid
            is Screen.Search -> screen.rid
            is Screen.Panel -> screen.rid
            else -> null
        }
    }

    /**
     * Whether the list's sheets and dialogs (preferences, "new", a room's actions and their
     * questions) close: whenever the list is not on screen ([listVisible] false), whatever took it
     * away (the navigation, a narrower window, a remade activity). A sheet of the list lives only
     * while the list stays on screen.
     */
    fun listSheetsClose(listVisible: Boolean): Boolean = !listVisible

    /**
     * Whether what the list opens (a row, a found row, "new", the directory, search everywhere,
     * the account screen) first asks the screen beside it whether it may be left
     * ([AppCore.holdsLeave]): only in two panes, beside a screen that is not the list.
     */
    fun listOpensAsk(twoPanes: Boolean, screen: Screen): Boolean = twoPanes && screen !is Screen.Home

    /**
     * Whether a tap on the list's row of room [rid] opens it: not when that room itself is the
     * screen beside the list (it is open already; opening again would drop what is under it);
     * over a thread, the details or a search of that room the tap shows the room.
     */
    fun rowTapOpens(screen: Screen, rid: String): Boolean = !(screen is Screen.Room && screen.rid == rid)

    /** The padding on each side (dp) that centres content at most [maxDp] wide in [paneDp]; 0 in a narrower pane. */
    fun sidePaddingDp(paneDp: Int, maxDp: Int): Int = ((paneDp - maxDp) / 2).coerceAtLeast(0)

    /**
     * The room's column under a composer [composerPx] tall in [totalPx] (as measured: inside it
     * `ComposerArea`'s Column serves the field's row first and gives the bars and uploads what is
     * left, which `LayoutTest`'s guard on that Column's shape keeps): the
     * timeline gets what is left only when that is at least one message row ([rowPx]), otherwise
     * no height at all (never a sliver of a message, which the read rule could take for seen);
     * each optional line ([optionalPx] in order: the connection strip, the unread bar, the typing
     * slot) shows only while the timeline keeps a row beside it.
     */
    fun roomColumn(totalPx: Int, composerPx: Int, optionalPx: List<Int>, rowPx: Int): RoomColumn {
        var left = totalPx - composerPx
        if (left < rowPx) return RoomColumn(0, optionalPx.map { it == 0 })
        val shown = optionalPx.map { h ->
            if (h == 0) {
                true
            } else if (left - h >= rowPx) {
                left -= h
                true
            } else {
                false
            }
        }
        return RoomColumn(left, shown)
    }
}

/** The room column's plan ([LayoutRules.roomColumn]): the timeline's height and which optional lines show. */
data class RoomColumn(val timelinePx: Int, val shown: List<Boolean>)
