package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.SendAvailability
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** What an intent of another app's "Share" says ([ShareRules]): the values of every shape, the texts, the addresses. */
class ShareRulesTest {
    private val own = "io.github.sokolcloud.rustket"

    /** An address as the platform's `Uri` gives its parts. */
    private data class Address(val scheme: String?, val authority: String?)

    private fun file(authority: String?, scheme: String? = "content") = Address(scheme, authority)

    private fun read(text: Any? = null, subject: Any? = null, stream: Any? = null): SharedContent<Address> = ShareRules.read(
        extra = { mapOf(ShareRules.EXTRA_TEXT to text, ShareRules.EXTRA_SUBJECT to subject, ShareRules.EXTRA_STREAM to stream)[it] },
        address = { it as? Address },
        readable = { PickedRules.readable(it.scheme, it.authority, "$own.files") && !ShareRules.own(it.authority, own) },
    )

    @Test
    fun theTextAndItsTitle() {
        val link = "https://example.com/a"
        for ((given, wanted) in listOf(
            (null to null) to null,
            ("" to " ") to null,
            (" hello \n" to null) to "hello",
            (link to "A page") to "A page\n$link",
            ("A page: $link" to "A page") to "A page: $link",
            (null to "A page") to "A page",
            (link to " two\r\n lines ") to "two lines\n$link",
            // Styled text, as any CharSequence.
            (StringBuilder("styled") to null) to "styled",
            (listOf("one", null, 5, "two") to null) to "one\ntwo",
            // Something else than a text.
            (7 to file("a.b")) to null,
        )) assertEquals("$given", wanted, read(given.first, given.second).text)
    }

    @Test
    fun aTextTooLongIsCutAndSaid() {
        assertFalse(read("a".repeat(ShareRules.MAX_TEXT)).cut)
        val long = read("a".repeat(ShareRules.MAX_TEXT - 1) + "\uD83D\uDE00 more")
        assertTrue(long.cut)
        assertEquals("no half character", "a".repeat(ShareRules.MAX_TEXT - 1), long.text)
        assertEquals(listOf(text("mobile.share_in.cut")), ShareRules.notices(long))
    }

    /** Neither is searched whole in the other: another app may send any length. */
    @Test
    fun theTextAndItsTitleAreCutBeforeTheyAreCompared() {
        val title = "t".repeat(ShareRules.MAX_SUBJECT)
        assertEquals("$title\nwords", read("words", title + "t".repeat(500)).text)
        assertEquals(title, read(null, title + "more").text)
        // The title stands in the text only beyond the cut.
        val c = read("a".repeat(ShareRules.MAX_TEXT) + " A page", "A page")
        assertTrue(c.cut)
        assertTrue(c.text!!.startsWith("A page\na"))
        assertEquals(ShareRules.MAX_TEXT, c.text!!.length)
        // Too long by its title alone.
        assertTrue(read("a".repeat(ShareRules.MAX_TEXT), "A page").cut)
    }

    @Test
    fun oneFileManyNoneAndBoth() {
        val a = file("media")
        val b = file("com.example.docs")
        assertEquals(listOf(a), read(stream = a).files)
        assertEquals(listOf(a, b), read(stream = listOf(a, b, a)).files)
        val both = read("words", stream = a)
        assertEquals("words" to listOf(a), both.text to both.files)
        // A list that holds something else, and values of another type.
        assertEquals(listOf(b), read(stream = listOf(null, "content://media/1", 3, b)).files)
        for (none in listOf(null, "content://media/1", 3, emptyList<Any>(), listOf(null))) {
            val c = read(stream = none)
            assertTrue("$none", c.isEmpty)
            assertEquals(listOf(text("mobile.share_in.nothing")), ShareRules.notices(c))
        }
    }

    @Test
    fun moreFilesThanAPickTakesAreCutAndSaid() {
        val all = (1..Staging.MAX_PICKED + 3).map { file("p$it") }
        val c = read(stream = all)
        assertEquals(all.take(Staging.MAX_PICKED), c.files)
        assertEquals(3, c.beyond)
        assertEquals(listOf(text("mobile.send_files.only_first", "count" to Staging.MAX_PICKED)), ShareRules.notices(c))
    }

    /** The app's private files are named by no one else: neither by a path nor through a provider of its own. */
    @Test
    fun onlyAddressesOfOtherAppsAreRead() {
        for (bad in listOf(
            file(null, "file"),
            file("", "file"),
            file("media", "file"),
            file("media", "CONTENT"),
            file("media", "http"),
            file("media", null),
            file(null),
            file(""),
            file("$own.files"),
            file("0@$own.files"),
            file("10@0@$own.files"),
            file("IO.GitHub.sokolcloud.Rustket.FILES"),
            file("$own.files:80"),
            file("$own.androidx-startup"),
            file(own),
        )) {
            val c = read("words", stream = listOf(bad, file("media")))
            assertEquals("$bad", listOf(file("media")), c.files)
            assertTrue("$bad", c.refused)
            assertEquals(listOf(text("mobile.send_files.read_failed")), ShareRules.notices(read(stream = bad)))
        }
        // Another app whose name only begins alike.
        assertEquals(1, read(stream = file("${own}2.files")).files.size)
        assertTrue(ShareRules.own(null, own))
    }

    @Test
    fun aShareIsTakenOnceAndOnlyFromAShare() {
        assertTrue(ShareRules.takes(ShareRules.SEND, 0, restored = false))
        assertTrue(ShareRules.takes(ShareRules.SEND_MULTIPLE, 1, restored = false))
        assertFalse(ShareRules.takes(ShareRules.SEND, 0, restored = true))
        assertFalse(ShareRules.takes(ShareRules.SEND, LinkGate.FLAG_FROM_HISTORY or 1, restored = false))
        for (action in listOf(null, "android.intent.action.VIEW", "android.intent.action.MAIN")) assertFalse(ShareRules.takes(action, 0, restored = false))
    }

    // Behind what is typed

    @Test
    fun theTextComesBehindTheTextThatIsThere() {
        val c = Composer()
        c.share("link")
        assertEquals("link", c.state.value.text)
        c.type("half a sentence")
        c.share("link")
        assertEquals("half a sentence\nlink", c.state.value.text)
        // A message being edited keeps the field: the text waits with the draft.
        assertTrue(c.beginEdit("m", "source", "source"))
        c.type("source, changed")
        assertTrue(c.share("more"))
        assertEquals("source, changed", c.state.value.text)
        c.cancelEdit()
        assertEquals("half a sentence\nlink\nmore", c.state.value.text)
    }

    @Test
    fun aSharedCommandIsOnlyText() {
        for (command in listOf("/leave", "/leave now", "/topic\nx", " /leave")) {
            val c = Composer()
            c.share(command)
            val out = c.begin(SendAvailability.Allowed)!!
            assertFalse(command, out.text.startsWith("/"))
            assertTrue(command, out.text.endsWith(command.trim()))
        }
        // No command: as it came. And behind a text nothing is a command.
        assertEquals("/usr/bin/env", ShareRules.behind("", "/usr/bin/env"))
        assertEquals("// note", ShareRules.behind(" ", "// note"))
        assertEquals("see\n/leave", ShareRules.behind("see", "/leave"))
    }

    @Test
    fun theCopiesOfOneShareAreBoundedTogether() {
        val much = 100L shl 30
        assertEquals(Staging.HARD_CAP, ShareRules.limit(0, much))
        assertEquals(1L, ShareRules.limit(Staging.HARD_CAP - 1, much))
        assertEquals(0L, ShareRules.limit(Staging.HARD_CAP, much))
        assertEquals("the disk is never filled", 5L, ShareRules.limit(0, ShareRules.KEEP_FREE + 5))
        assertEquals(0L, ShareRules.limit(0, 100))
    }

    @Test
    fun itsWordsAreThereAndNothingPrintsWhatWasShared() {
        for (t in listOf("title", "workspace", "again", "terms", "cut", "nothing")) assertResolvable(text("mobile.share_in.$t"))
        assertEquals(text("mobile.share_in.terms"), ShareRules.again(terms = true))
        val c = read("secret-words", "secret-title", file("secret.host"))
        val shown = "$c ${Shared(c.text, emptyList())} ${OpenPick.share("S", listOf("S"), Shared(c.text, emptyList()))}"
        assertFalse(shown, "secret" in shown)
        assertNull(read().text)
    }
}
