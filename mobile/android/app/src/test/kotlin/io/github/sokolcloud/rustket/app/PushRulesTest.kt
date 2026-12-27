package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.PushNoteKind
import io.github.sokolcloud.rustket.ffi.TextValue
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** Which pushes become notifications and how ([PushRules]), over a table of notes. */
class PushRulesTest {
    private fun decide(n: io.github.sokolcloud.rustket.ffi.PushNote?, foreground: Boolean = false, on: Boolean = true, several: Boolean = false) =
        PushRules.decide(n, foreground, on, several, at = 7, now = 9)

    private fun plain(t: PushText?): String? = (t as? PushText.Plain)?.text

    private fun key(t: PushText?): String? = (t as? PushText.Localized)?.text?.key

    @Test
    fun aMessageInTheBackgroundIsShownAsItsRoomsLine() {
        val s = decide(note(room = "r1"))!!
        assertEquals(PushChannel.MESSAGES, s.channel)
        assertEquals("acc|r1", s.tag)
        assertEquals("Bob", plain(s.title))
        assertEquals(MARKER_TEXT, plain(s.line))
        assertEquals(PushTarget("acc", "r1", null), s.target)
        assertEquals("Work chat", s.accountName)
        assertEquals(7L, s.at)
        assertEquals(9L, s.now)
        assertEquals("m1", s.lineId)
    }

    /** Its own notification, whose tap opens what each of its lines is in. */
    @Test
    fun aThreadsReplyIsShownApartFromItsRoom() {
        fun titled(s: PushShown) = key(s.title) to ((s.title as PushText.Localized).text.args.single().value as TextValue.Text).value
        val s = decide(note(thread = "t1"))!!
        assertEquals("acc|r1|t1", s.tag)
        assertEquals("mobile.push.thread_title" to "Bob", titled(s))
        assertEquals(MARKER_TEXT, plain(s.line))
        assertEquals(PushTarget("acc", "r1", "t1"), s.target)
        val tags = listOf(note(), note(thread = "t1"), note(thread = "t2"), note(room = "r2", thread = "t1")).map { decide(it)!!.tag }
        assertEquals(tags.toString(), 4, tags.toSet().size)
        // The workspace stands before the room's name.
        assertEquals("mobile.push.thread_title" to "Work chat · general", titled(decide(note(title = "general", thread = "t1"), several = true)!!))
        assertEquals("mobile.push.thread_title" to "Work chat", titled(decide(note(kind = PushNoteKind.ID_ONLY, thread = "t1"))!!))
        assertNull(decide(note(title = null, accountName = null, thread = "t1"))!!.title)
        // A reply whose thread is not known stays with the room, as does a thread without its room.
        for (n in listOf(note(inThread = true), note(room = null, thread = "t1"))) {
            val shown = decide(n)!!
            assertEquals("acc|${n.roomId.orEmpty()}", shown.tag)
            assertEquals("Bob", plain(shown.title))
        }
    }

    @Test
    fun roomMessagesAreNotShownInTheForegroundAPlainNoteIs() {
        assertNull(decide(note(), foreground = true))
        assertNull(decide(note(kind = PushNoteKind.ID_ONLY, title = null, text = null), foreground = true))
        val p = decide(note(kind = PushNoteKind.PLAIN, account = null, room = null, title = "Test", text = "Hello"), foreground = true)!!
        assertEquals(PushChannel.OTHER, p.channel)
        assertEquals(PushRules.PLAIN_TAG, p.tag)
        assertEquals("Test", plain(p.title))
        assertEquals("Hello", plain(p.line))
        assertNull(p.target)
    }

    @Test
    fun nothingIsShownWhileNotificationsAreOff() {
        for (kind in PushNoteKind.entries) assertNull(kind.name, decide(note(kind = kind), on = false))
        assertNull(decide(null))
    }

    @Test
    fun anIdOnlyNoteShowsTheAccountAndNewMessage() {
        val s = decide(note(kind = PushNoteKind.ID_ONLY, room = null, title = null, text = null))!!
        assertEquals("Work chat", plain(s.title))
        assertEquals("desktop.hidden_body", key(s.line))
        assertEquals("acc|", s.tag)
        assertEquals(PushTarget("acc", null, null), s.target)
        assertEquals("m1", s.lineId)
    }

    /** Two rooms of one name in two workspaces are told apart; the name stands there once. */
    @Test
    fun withSeveralAccountsANoteNamesItsWorkspace() {
        val idOnly = note(kind = PushNoteKind.ID_ONLY, title = null, text = null)
        val table = listOf(
            // (note, several accounts, title)
            Triple(note(), true, "Work chat · Bob"),
            Triple(note(), false, "Bob"),
            Triple(note(encrypted = true, text = null), true, "Work chat · Bob"),
            Triple(note(title = null, roomName = "general"), true, "Work chat · general"),
            // The title says it already.
            Triple(note(title = null), true, "Work chat"),
            Triple(note(title = "Work chat"), true, "Work chat"),
            Triple(idOnly, true, "Work chat"),
            Triple(note(kind = PushNoteKind.PLAIN, account = null), true, "Bob"),
            Triple(note(accountName = null), true, "Bob"),
        )
        for ((i, row) in table.withIndex()) {
            val (n, several, title) = row
            val s = decide(n, several = several)!!
            assertEquals("$i", title, plain(s.title))
            assertFalse(s.toString(), s.toString().contains("Work chat"))
        }
    }

    /** Android cuts a title at its end: the workspace stands before all that a member can choose, and is short. */
    @Test
    fun aTitleBeginsWithItsWorkspaceWhateverTheRoomIsCalled() {
        val long = "customer-support-escalations-emea"
        val smile = "\uD83D\uDE00"
        val table = listOf(
            // (the workspace, the push's title, the notification's)
            Triple("Work", long, "Work · $long"),
            Triple("Home", long, "Home · $long"),
            // A name that claims another workspace.
            Triple("Home", "Anna Smith · Work" + "\u2800".repeat(40), "Home · Anna Smith · Work" + "\u2800".repeat(40)),
            Triple("Home", "Work · Bob", "Home · Work · Bob"),
            // An address (two workspaces of one name).
            Triple("https://chat.example.com/", "Bob", "chat.example.com · Bob"),
            Triple("http://10.0.2.2:3000", "Bob", "10.0.2.2:3000 · Bob"),
            Triple("https://rocketchat.example.com/team", "Bob", "rocketchat.e…om/team · Bob"),
            Triple("https://rocketchat-test.example.com", "Bob", "rocketchat-t…ple.com · Bob"),
            Triple("https://rocketchat-staging.example.com", "Bob", "rocketchat-s…ple.com · Bob"),
            Triple("https://rocketchat.eu.example.com", "Bob", "rocketchat.e…ple.com · Bob"),
            Triple("https://rocketchat.us.example.com", "Bob", "rocketchat.u…ple.com · Bob"),
            // A long name keeps both of its ends.
            Triple("Acme Corporation Europe", "Bob", "Acme Cor…Europe · Bob"),
            Triple("Acme Corporation Asia", "Bob", "Acme Cor…on Asia · Bob"),
            // Characters of two units are never cut in half.
            Triple(smile.repeat(16), "Bob", smile.repeat(16) + " · Bob"),
            Triple(smile.repeat(17), "Bob", smile.repeat(8) + "…" + smile.repeat(7) + " · Bob"),
        )
        for ((name, title, shown) in table) {
            assertEquals(shown, plain(decide(note(title = title, accountName = name), several = true)!!.title))
            assertEquals("one account", title, plain(decide(note(title = title, accountName = name))!!.title))
        }
    }

    @Test
    fun theTextsFallBackInOrder() {
        val table = listOf(
            // (title, room name, sender, text, encrypted) -> (title, line)
            Triple(note(title = null, roomName = "general", sender = "Ann"), "general", MARKER_TEXT),
            Triple(note(title = " ", roomName = null, sender = "Ann"), "Ann", MARKER_TEXT),
            Triple(note(title = null, roomName = null, sender = null), "Work chat", MARKER_TEXT),
            Triple(note(text = null), "Bob", "desktop.hidden_body"),
            Triple(note(text = "", encrypted = true), "Bob", "desktop.encrypted_body"),
            Triple(note(text = "Encrypted message from the server", encrypted = true), "Bob", "Encrypted message from the server"),
        )
        for ((n, title, line) in table) {
            val s = decide(n)!!
            assertEquals(title, plain(s.title))
            assertEquals(line, plain(s.line) ?: key(s.line))
        }
    }

    @Test
    fun aPlainNoteNeedsATitleOrAText() {
        assertNull(decide(note(kind = PushNoteKind.PLAIN, account = null, title = " ", text = null)))
        val onlyTitle = decide(note(kind = PushNoteKind.PLAIN, account = null, title = "T", text = null))!!
        assertNull(onlyTitle.title)
        assertEquals("T", plain(onlyTitle.line))
    }

    @Test
    fun aThreadIsOpenedOnlyWithItsRoom() {
        val s = decide(note(room = null, thread = "t1"))!!
        assertEquals(PushTarget("acc", null, null), s.target)
    }

    @Test
    fun aRoomKeepsItsLastEightLines() {
        fun line(n: Int) = PushLine("line $n", n.toLong(), "m$n")
        fun after(shown: Iterable<Int>, new: Int) = PushRules.lines(shown.map(::line), line(new))?.map { it.at.toInt() }
        assertEquals(listOf(1), after(IntRange.EMPTY, 1))
        assertEquals((3..10).toList(), after(1..9, 10))
        assertEquals((1..8).toList(), after(1..7, 8))
        // One that comes after a later one stands before it; of the same time, after it.
        assertEquals(listOf(3, 4, 5), after(listOf(3, 5), 4))
        assertEquals((3..10).toList(), after(listOf(2, 3, 4, 5, 6, 7, 8, 10), 9))
        val same = PushRules.lines(listOf(PushLine("a", 1, "m1")), PushLine("b", 1, "m2"))
        assertEquals(listOf("a", "b"), same?.map { it.text })
    }

    /** Android 16 drops a notification whose own time is more than 14 days back. */
    @Test
    fun aNotificationIsNeverTooOldToBePosted() {
        val day = 24 * 3_600_000L
        val now = 1_700_000_000_000L
        // (days since its message was sent, days back of the notification's time)
        for ((sent, shown) in listOf(0L to 0L, 1L to 1L, 13L to 13L, 15L to 13L, 27L to 13L)) {
            val line = PushLine("x", now - sent * day, "m1")
            assertEquals("$sent", now - shown * day, PushRules.shownTime(listOf(line), now))
        }
        // The newest line counts, and each keeps its own time.
        val lines = PushRules.lines(listOf(PushLine("a", now - 20 * day, "m1")), PushLine("b", now - day, "m2"))!!
        assertEquals(now - day, PushRules.shownTime(lines, now))
        assertEquals(now - 20 * day, lines.first().at)
    }

    @Test
    fun aMessageHasOneLine() {
        val shown = listOf(PushLine("a", 1, "m1"), PushLine("b", 2, null))
        // The same push again, whatever it says now: nothing to show.
        assertNull(PushRules.lines(shown, PushLine("a", 5, "m1")))
        // Another message with the same text, and lines whose message is not known: added.
        assertEquals(3, PushRules.lines(shown, PushLine("a", 1, "m2"))?.size)
        assertEquals(3, PushRules.lines(shown, PushLine("b", 2, null))?.size)
    }

    @Test
    fun aLineHasTheTimeItsMessageWasSent() {
        val now = 1_700_000_000_000L
        // (sent, the line's time): unknown, wrong or in the future falls back to now.
        val table = listOf(0L to now, -5L to now, now + 1 to now, Long.MAX_VALUE to now, now to now, now - 3_600_000 to now - 3_600_000)
        for ((sent, at) in table) assertEquals("$sent", at, PushRules.sentAt(sent, now))
    }

    @Test
    fun aNoticeNeedsTheSwitchTheTermsAndTheBackground() {
        for (notice in PushNotice.entries) {
            for (foreground in listOf(false, true)) for (on in listOf(false, true)) for (pending in listOf(false, true)) {
                val s = PushRules.notice(notice, foreground, on, pending, at = 7, now = 9)
                assertEquals("$notice $foreground $on $pending", on && !foreground && !pending, s != null)
            }
            val s = PushRules.notice(notice, foreground = false, on = true, held = false, at = 7, now = 9)!!
            assertEquals(notice.key, key(s.line))
            assertNull(s.title)
            assertNull("opens the app as it is", s.target)
            // One of a kind, and never an account's or a room's tag.
            val line = PushLine("x", s.at, s.lineId)
            assertNull(PushRules.lines(listOf(line), line))
            assertFalse(s.tag, '|' in s.tag || s.tag == PushRules.PLAIN_TAG)
        }
        assertEquals("desktop.hidden_body", PushNotice.UNREAD.key)
        assertEquals("mobile.push.missed", PushNotice.MISSED.key)
        assertEquals(PushNotice.entries.size, PushNotice.entries.map { it.tag }.toSet().size)
    }

    @Test
    fun noShownNoteOrTextSaysWhatItCarries() {
        val s = decide(note())!!
        for (x in listOf(s.toString(), s.title.toString(), s.line.toString(), s.target.toString(), PushLine(MARKER_TEXT, 7, "r1").toString())) {
            assertFalse(x, x.contains(MARKER_TEXT) || x.contains("Bob") || x.contains("r1") || x.contains("acc"))
        }
        assertTrue(s.toString().contains("MESSAGE"))
    }
}
