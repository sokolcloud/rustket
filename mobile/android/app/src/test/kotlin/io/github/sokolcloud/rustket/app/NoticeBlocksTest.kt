package io.github.sokolcloud.rustket.app

import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/** The third-party notices cut into blocks: nothing lost or reordered, no block over the limit. */
class NoticeBlocksTest {
    /** [text] as the blocks give it back: runs of blank lines as one, none at either end. */
    private fun normal(text: String) = text.replace(Regex("\n{2,}"), "\n\n").trim('\n')

    private fun check(text: String, max: Int): List<NoticeBlock> {
        val blocks = NoticeBlocks.split(text, max)
        assertEquals(normal(text), NoticeBlocks.join(blocks))
        for (b in blocks) {
            assertTrue("a block of ${b.text.length} > $max", b.text.length <= max)
            assertTrue("an empty block", b.text.isNotEmpty())
        }
        return blocks
    }

    @Test
    fun anEmptyTextHasNoBlocks() {
        assertEquals(emptyList<NoticeBlock>(), NoticeBlocks.split(""))
        assertEquals(emptyList<NoticeBlock>(), NoticeBlocks.split("\n\n\n"))
    }

    @Test
    fun blankLinesSeparateBlocksAndRunsOfThemCountAsOne() {
        val blocks = check("\n\nTitle\n=====\n\n\n\nfirst line\nsecond line\n\nlast\n", 4_000)
        assertEquals(listOf("Title\n=====", "first line\nsecond line", "last"), blocks.map { it.text })
        assertEquals(listOf(NoticeJoint.PARAGRAPH, NoticeJoint.PARAGRAPH, NoticeJoint.PARAGRAPH), blocks.map { it.joint })
    }

    @Test
    fun aLineOfSpacesIsContent() {
        assertEquals(listOf(NoticeBlock("a\n   \nb", NoticeJoint.PARAGRAPH)), NoticeBlocks.split("a\n   \nb"))
    }

    @Test
    fun crlfIsReadAsLf() {
        assertEquals("a\nb\n\nc", NoticeBlocks.join(NoticeBlocks.split("a\r\nb\r\n\r\nc\r\n")))
    }

    @Test
    fun aLongBlockIsCutAtLineEnds() {
        val lines = (1..100).map { "line number $it of the license" }
        val text = lines.joinToString("\n")
        val blocks = check(text, 200)
        assertTrue(blocks.size > 10)
        assertEquals(NoticeJoint.LINE, blocks[1].joint)
        // Every block ends at a line end.
        for (b in blocks) assertTrue(b.text.lines().all { it in lines })
    }

    @Test
    fun aTextWithoutBlankLines() {
        val text = (1..3_000).joinToString("\n") { "Copyright (c) $it someone" }
        val blocks = check(text, NoticeBlocks.MAX_BLOCK)
        assertTrue(blocks.size > 1)
        assertTrue(blocks.drop(1).all { it.joint == NoticeJoint.LINE })
    }

    @Test
    fun aLineLongerThanTheLimitIsCutWithinIt() {
        // A pair at 29 and 30: the cut at 30 would split it.
        val long = "x".repeat(29) + "😀" + "y".repeat(30)
        val blocks = check("a\n$long\nb\n\nc", 10)
        assertTrue(blocks.any { it.joint == NoticeJoint.NONE })
        // A surrogate pair stays whole.
        for (b in blocks) {
            assertTrue(!b.text.last().isHighSurrogate() && !b.text.first().isLowSurrogate())
        }
    }

    @Test
    fun theGeneratedNotices() {
        // Passed by app/build.gradle.kts (NoticesFile).
        val path = checkNotNull(System.getProperty("rustket.noticesFile")) { "rustket.noticesFile not set" }
        val text = File(path).readText()
        assertTrue(text.startsWith("Third-party software in Rustket for Android\n"))
        val blocks = check(text, NoticeBlocks.MAX_BLOCK)
        assertTrue(blocks.size > 100)
    }
}
