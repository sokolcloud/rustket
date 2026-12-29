package io.github.sokolcloud.rustket.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * [TextLimits.fit]: an edit past a text's limit keeps only what fits of what it put in, where it was
 * put, and never cuts the rest of the text; never inside a surrogate pair or an emoji of several.
 */
class TextLimitsTest {
    private fun fit(old: String, new: String, max: Int): String {
        val out = TextLimits.fit(old, new, max)
        assertTrue("over the limit: ${out.codePointCount(0, out.length)} > $max", out.codePointCount(0, out.length) <= max)
        out.forEachIndexed { i, c ->
            val paired = when {
                Character.isHighSurrogate(c) -> i + 1 < out.length && Character.isLowSurrogate(out[i + 1])
                Character.isLowSurrogate(c) -> i > 0 && Character.isHighSurrogate(out[i - 1])
                else -> true
            }
            assertTrue("a lone surrogate at $i", paired)
        }
        return out
    }

    @Test
    fun aCharacterInsertedIntoATextAtItsLimitChangesNothing() {
        val old = "abcdefghij"
        assertEquals(old, fit(old, "X$old", 10))
        assertEquals(old, fit(old, "abcdeXfghij", 10))
        assertEquals(old, fit(old, "${old}X", 10))
        // The same letter as its neighbour: still nothing pushed off the end.
        assertEquals(old, fit(old, "a$old", 10))
        assertEquals(old, fit(old, "abcdeefghij", 10))
    }

    @Test
    fun aPasteTakesWhatFitsWhereItWasPutAndTheOldEndStaysWhole() {
        // Ten under the limit, a paste of sixteen in the middle: its first ten, the old end whole.
        val old = "abcdefghijklmnopqrst"
        val paste = "0123456789ABCDEF"
        assertEquals("abcdefghij0123456789klmnopqrst", fit(old, old.substring(0, 10) + paste + old.substring(10), 30))
        // A selection replaced by a longer text: what fits of the new text, in its place.
        assertEquals("abc123def", fit("abcXYZdef", "abc1234567def", 9))
        // A shorter replacement stays within the limit and is taken as it is.
        assertEquals("abc1def", fit("abcXYZdef", "abc1def", 9))
    }

    @Test
    fun aPairAtEachEdgeIsKeptOrDroppedWhole() {
        val grin = "😀" // U+1F600
        val beam = "😁" // U+1F601: the same high surrogate
        val chess = "🨀" // U+1FA00: the same low surrogate
        // The prefix's end: the common prefix would end inside the pair.
        assertEquals("ab${beam}cd", fit("ab${grin}cd", "ab${beam}Zcd", 5))
        // The suffix's start: the common suffix would start inside the pair.
        assertEquals("abZcd", fit("ab${grin}cd", "abZ${chess}cd", 5))
        // The cut: a pair that fits is kept whole, one past the room is dropped whole.
        assertEquals("ab${grin}cd", fit("abcd", "ab$grin${grin}cd", 5))
        assertEquals("abx${grin}cd", fit("abcd", "abx${grin}ycd", 6))
        assertEquals("abxycd", fit("abcd", "abxy${grin}cd", 6))
        assertEquals("ab${grin}${grin}", fit("ab$grin", "ab$grin$grin$grin", 4))
    }

    @Test
    fun whatIsDrawnAsOneIsKeptOrDroppedWhole() {
        val family = "👨‍👩‍👧"
        for (max in 0..4) assertEquals("$max", "", TextLimits.cut(family, max))
        assertEquals(family, TextLimits.cut(family + "x", 5))
        assertEquals("x", TextLimits.cut("x$family", 5))
        assertEquals("🇷🇸", TextLimits.cut("🇷🇸🇷🇸", 3))
        assertEquals("a", fit("a", "a👍🏽", 2))
        // What the user had stays, also where the insertion joins it.
        assertEquals("👨", fit("👨", "👨\u200d👩", 2))
        // More than an emoji can be, joined to one: cut where it must.
        assertEquals(100, TextLimits.cut("e" + "\u0301".repeat(200), 100).length)
    }

    @Test
    fun aTextWithinTheLimitAnOldOverItAndAnEmptyOld() {
        // Within the limit: returned as it is, also when it shares nothing with the old text.
        assertEquals("xyz", fit("abc", "xyz", 5))
        assertEquals("vwxyz", fit("abc", "vwxyz", 5))
        assertEquals("", fit("abcdefghij", "", 10))
        // An old text over the limit: the new one cut at the limit.
        assertEquals("abcdefXghi", fit("abcdefghijkl", "abcdefXghijkl", 10))
        assertEquals("abcdefghij", fit("abcdefghijkl", "abcdefghijk", 10))
        // An empty old text: the new one's first code points.
        assertEquals("xxxxxxxxxx", fit("", "x".repeat(12), 10))
    }
}
