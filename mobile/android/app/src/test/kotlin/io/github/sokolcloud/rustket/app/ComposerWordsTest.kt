package io.github.sokolcloud.rustket.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/** Words that come into a composer from elsewhere ([Composer.add]): nothing typed or kept there is lost. */
class ComposerWordsTest {
    private val c = Composer()

    @Test
    fun wordsGoIntoAnEmptyFieldOrBehindWhatIsThere() {
        c.add("hello")
        assertEquals("hello", c.state.value.text)
        c.add("again")
        assertEquals("hello\nagain", c.state.value.text)
    }

    @Test
    fun theDraftTheCoreKeepsStaysBeforeThem() {
        c.add("hello")
        c.kept("a draft")
        assertEquals("a draft\nhello", c.state.value.text)
        // Once only.
        c.kept("a draft")
        assertEquals("a draft\nhello", c.state.value.text)
    }

    @Test
    fun wordsChangedBeforeTheDraftWasReadStayAsTheyAre() {
        c.add("hello")
        c.type("hello you")
        c.kept("a draft")
        assertEquals("hello you", c.state.value.text)
    }

    @Test
    fun wordsWaitAsideWhileAMessageIsEdited() {
        c.type("a draft")
        assertTrue(c.beginEdit("m", "source", "source"))
        c.add("hello")
        assertEquals("source", c.state.value.text)
        assertEquals("a draft\nhello", c.state.value.draftText)
    }
}
