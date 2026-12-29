package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.Collapsed
import io.github.sokolcloud.rustket.ffi.Delivery
import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FollowState
import io.github.sokolcloud.rustket.ffi.MessageRow
import io.github.sokolcloud.rustket.ffi.ReactionStub
import io.github.sokolcloud.rustket.ffi.ThreadSummary
import io.github.sokolcloud.rustket.ffi.UnsentMark
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * Rows of ignored and blocked authors (`MessageRow.collapsed`): one quiet line with the desktop's
 * text in place of the message until a tap shows it, per row, for the life of the timeline.
 */
class CollapsedRowsTest {
    private fun full(collapsed: Collapsed?, delivery: Delivery = Delivery.Sent): MessageRow = message(
        "m",
        1,
        attachments = listOf(AttachmentFixtures.image()),
        reactions = listOf(ReactionStub(":+1:", "👍", null, 1u, false)),
        thread = ThreadSummary(4u, 10L, emptyList(), FollowState.FOLLOWING, null),
        inThread = "t",
        delivery = delivery,
    ).copy(collapsed = collapsed)

    @Test
    fun eachMarkSaysTheDesktopsLineAndWhatATapDoes() {
        assertEquals(text("room_timeline.message_ignored"), CollapseRules.line(Collapsed.IGNORED_AUTHOR))
        assertEquals(text("moderation.message_blocked"), CollapseRules.line(Collapsed.BLOCKED_AUTHOR))
        for (c in Collapsed.entries) assertResolvable(CollapseRules.line(c))
        assertEquals(text("mobile.room.show_message"), CollapseRules.action())
        assertResolvable(CollapseRules.action())
    }

    @Test
    fun aCollapsedRowDrawsItsAuthorAndTheLineAndNothingOfTheMessage() {
        for (c in Collapsed.entries) {
            val row = full(c)
            assertEquals(c, CollapseRules.collapsed(row, shown = false))
            // In the room and in a thread, at the head of a group or within it.
            assertEquals(setOf(RowPart.HEADER, RowPart.COLLAPSED_LINE), CollapseRules.parts(row, shown = false, grouped = false, inRoom = true))
            assertEquals(setOf(RowPart.COLLAPSED_LINE), CollapseRules.parts(row, shown = false, grouped = true, inRoom = true))
            assertEquals(setOf(RowPart.HEADER, RowPart.COLLAPSED_LINE), CollapseRules.parts(row, shown = false, grouped = false, inRoom = false))
        }
    }

    @Test
    fun aShownRowIsDrawnAsAnyOtherAndAnUnmarkedOneNeverCollapses() {
        val everything = setOf(
            RowPart.IN_THREAD, RowPart.HEADER, RowPart.BODY, RowPart.NOTES, RowPart.ATTACHMENTS, RowPart.REACTIONS, RowPart.THREAD,
        )
        for (c in Collapsed.entries) {
            val row = full(c)
            assertNull(CollapseRules.collapsed(row, shown = true))
            assertEquals(everything, CollapseRules.parts(row, shown = true, grouped = false, inRoom = true))
        }
        val plain = full(null)
        assertNull(CollapseRules.collapsed(plain, shown = false))
        assertEquals(everything, CollapseRules.parts(plain, shown = false, grouped = false, inRoom = true))
        // In a thread: no thread bar and no "in thread" line, as before.
        assertEquals(
            setOf(RowPart.HEADER, RowPart.BODY, RowPart.NOTES, RowPart.ATTACHMENTS, RowPart.REACTIONS),
            CollapseRules.parts(plain, shown = false, grouped = false, inRoom = false),
        )
        // An unsent reply that would be a thread's first: its line, though there is no summary; none in a thread.
        for (mark in UnsentMark.entries) {
            val first = message("f", 1, threadUnsent = mark)
            assertTrue(RowPart.THREAD in CollapseRules.parts(first, shown = false, grouped = false, inRoom = true))
            assertFalse(RowPart.THREAD in CollapseRules.parts(first, shown = false, grouped = false, inRoom = false))
        }
        assertFalse(RowPart.THREAD in CollapseRules.parts(message("n", 1), shown = false, grouped = false, inRoom = true))
        // A system message is never collapsed, whatever the mark.
        val system = message("s", 2, body = io.github.sokolcloud.rustket.ffi.MessageBody.System(text("room_render.sys.rm")))
            .copy(collapsed = Collapsed.IGNORED_AUTHOR)
        assertNull(CollapseRules.collapsed(system, shown = false))
        // A failed send's line stays (the facade never marks one's own row; the line is the user's way to retry).
        val failed = full(Collapsed.BLOCKED_AUTHOR, Delivery.Failed(ErrorInfo(ErrorKind.Network, null)))
        assertTrue(RowPart.FAILED in CollapseRules.parts(failed, shown = false, grouped = true, inRoom = true))
    }

    @Test
    fun whatIsShownIsKeptWithTheTimelineAndForgottenWithIt() {
        val memory = ListMemory(1u)
        assertTrue(memory.shown.value.isEmpty())
        memory.show("m")
        memory.show("m")
        assertEquals(setOf("m"), memory.shown.value)
        memory.show("n")
        assertEquals(setOf("m", "n"), memory.shown.value)
        // A new timeline starts afresh.
        assertTrue(ListMemory(2u).shown.value.isEmpty())
    }

    /** The row composable draws the line in place of the message and loads nothing of it (no picture loader is reached). */
    @Test
    fun theRowDrawsTheLineBeforeAndInsteadOfTheMessage() {
        val rel = "src/main/kotlin/io/github/sokolcloud/rustket/ui/MessageRow.kt"
        val file = listOf(java.io.File(rel), java.io.File("app/$rel")).firstOrNull { it.isFile } ?: error("$rel not found")
        val code = SourceGuard.stripComments(file.readText())
        val line = code.substringAfter("fun MessageLine(").substringBefore("\n}\n")
        assertTrue(line.contains("val collapsed = CollapseRules.collapsed(row, shown)"))
        assertTrue(line.contains("val parts = CollapseRules.parts(row, shown, item.grouped, inRoom = session.thread == null)"))
        val branch = line.substringAfter("if (collapsed != null) {").substringBefore("return@Column")
        assertTrue(branch.contains("CollapsedLine(collapsed, show, openMenu, menuLabel, Modifier.readerStop(here))"))
        // The tap shows the row and only then says it.
        assertTrue(line.contains("val show = {\n        onShow(row.id)\n"))
        // Inside the branch: nothing of the message.
        for (banned in listOf("Body(", "Attachments(", "Reactions(", "ThreadLine(", "RichBlocks(", "Image", "Picture", "Note(", "model.")) {
            assertFalse("$banned in the collapsed branch", branch.contains(banned))
        }
        // Everything that draws or loads the message comes after the branch's return.
        val start = line.indexOf("if (collapsed != null) {")
        for (part in listOf("Body(row, model.body", "Attachments(", "Reactions(serverId", "ThreadLine(serverId", "InThreadLine(it)")) {
            val at = line.indexOf(part)
            assertTrue("$part drawn", at >= 0)
            if (part != "InThreadLine(it)") assertTrue("$part after the collapsed branch", at > start)
        }
        assertTrue(line.contains("if (RowPart.IN_THREAD in parts) row.inThread?.let {"))
        assertTrue(line.contains("if (RowPart.HEADER in parts) Header("))
        // An unsent reply is said beside the replies, there and on the row of the Threads page.
        assertTrue(line.contains("ThreadLine(serverId, row.thread, row.threadUnsent, "))
        val threadLine = code.substringAfter("private fun ThreadLine(").substringBefore("\n}\n")
        assertTrue(threadLine.contains("unsent?.let { UnsentReply(it, givesWay) }"))
        // Never the mark alone, which would read as the message's own: "0 replies" where there is no summary.
        assertTrue(threadLine.contains("tr(RowTexts.replies(summary?.replies ?: 0uL))"))
        assertTrue(threadLine.contains("takeIf { unsent == null }"))
        assertTrue(java.io.File(file.parentFile, "ThreadListScreen.kt").readText().contains("row.unsent?.let { UnsentReply(it) }"))
        // Nothing of it is copied or read out either.
        assertTrue(line.contains("is MessageBody.Rich -> collapsed == null && "))
        assertTrue(line.contains("else -> collapsed?.let { resolver.resolve(CollapseRules.line(it)) }"))
        // The row's long press is keyed by what its menu reads: after "Show message" the menu has "Copy text".
        val presses = line.lines().filter { it.contains(".pointerInput(") && it.contains("openMenu") }
        assertEquals(1, presses.size)
        assertTrue(presses.single(), presses.single().contains(".pointerInput(row.id, row.revision, hasText)"))
        // The line's tap shows it; its long press is the row's menu.
        val collapsedLine = code.substringAfter("private fun CollapsedLine(").substringBefore("\n}\n")
        assertTrue(collapsedLine.contains("onClickLabel = tr(CollapseRules.action()),"))
        assertTrue(collapsedLine.contains("onLongClick = openMenu,"))
        assertTrue(collapsedLine.contains(".heightIn(min = 48.dp)"))
        // The screen keeps what was shown with the timeline's memory.
        val screenRel = "src/main/kotlin/io/github/sokolcloud/rustket/ui/RoomScreen.kt"
        val screen = SourceGuard.stripComments(
            (listOf(java.io.File(screenRel), java.io.File("app/$screenRel")).firstOrNull { it.isFile } ?: error("$screenRel not found")).readText(),
        )
        assertTrue(screen.contains("shown = item.row.id in shownRows,"))
        assertTrue(screen.contains("onShow = memory::show,"))
    }
}
