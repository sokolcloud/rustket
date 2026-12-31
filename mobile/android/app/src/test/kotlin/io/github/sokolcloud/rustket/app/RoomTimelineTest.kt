package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.BlockKind
import io.github.sokolcloud.rustket.ffi.Delivery
import io.github.sokolcloud.rustket.ffi.EmojiRef
import io.github.sokolcloud.rustket.ffi.EncryptedReason
import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FollowState
import io.github.sokolcloud.rustket.ffi.MentionKind
import io.github.sokolcloud.rustket.ffi.MentionRef
import io.github.sokolcloud.rustket.ffi.MessageBody
import io.github.sokolcloud.rustket.ffi.RichText
import io.github.sokolcloud.rustket.ffi.ThreadInfo
import java.time.LocalDate
import java.time.ZoneId
import java.time.ZonedDateTime
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** A message's text to what is drawn; the list's grouping, days, divider and top. */
class RoomTimelineTest {
    private val moscow = ZoneId.of("Europe/Moscow")

    /** Milliseconds of a Moscow wall-clock time on 2026-12-02 (or [day]). */
    private fun at(hour: Int, minute: Int, second: Int = 0, day: Int = 2) =
        ZonedDateTime.of(2026, 12, day, hour, minute, second, 0, moscow).toInstant().toEpochMilli()

    private fun blocks(vararg b: io.github.sokolcloud.rustket.ffi.TextBlock, me: String? = "alice") =
        RichRules.blocks(RichText(b.toList()), me) { ms -> "T$ms" }

    @Test
    fun everyBlockKindIsDrawnAsItsKind() {
        val out = blocks(
            block(BlockKind.Paragraph, 0, span("p")),
            block(BlockKind.Paragraph, 0),
            block(BlockKind.Heading(1u), 0, span("h1")),
            block(BlockKind.Heading(9u), 0, span("h9")),
            block(BlockKind.Code("rust"), 0, span("fn main() {}")),
            block(BlockKind.Code(" "), 0, span("x")),
            block(BlockKind.ListItem(true, 3uL, 0u), 0, span("third")),
            block(BlockKind.ListItem(false, null, 1u), 0, span("bullet")),
            block(BlockKind.Task(true), 0, span("done")),
            block(BlockKind.Task(false), 0, span("todo")),
            block(BlockKind.BigEmoji, 0, span("🎉", emoji = EmojiRef("tada", "🎉", null))),
            block(BlockKind.Rule, 0),
        )
        assertEquals(
            listOf(
                RichKind.Paragraph, RichKind.Paragraph, RichKind.Heading(1), RichKind.Heading(4), RichKind.Code("rust"),
                RichKind.Code(null), RichKind.Item("3.", 0), RichKind.Item(RichRules.BULLET, 1), RichKind.Task(true),
                RichKind.Task(false), RichKind.BigEmoji, RichKind.Rule,
            ),
            out.map { it.kind },
        )
        // An empty paragraph is a blank line; a code block's text is monospace throughout.
        assertTrue(out[1].runs.isEmpty())
        assertTrue(out[4].runs.single().code)
        assertTrue(out[10].runs.single().emoji)
    }

    @Test
    fun everySpanStyleIsKept() {
        val runs = blocks(
            block(
                BlockKind.Paragraph,
                0,
                span("b", bold = true),
                span("i", italic = true),
                span("s", strike = true),
                span("c", code = true),
                span("hidden", spoiler = true),
                span("bi", bold = true, italic = true),
            ),
        ).single().runs
        assertEquals(RichRun("b", bold = true), runs[0])
        assertEquals(RichRun("i", italic = true), runs[1])
        assertEquals(RichRun("s", strike = true), runs[2])
        assertEquals(RichRun("c", code = true), runs[3])
        assertEquals(RichRun("hidden", spoiler = true), runs[4])
        assertEquals(RichRun("bi", bold = true, italic = true), runs[5])
    }

    @Test
    fun aHiddenSpoilerIsReadAsItsLabelOncePerSpoiler() {
        val runs = listOf(
            RichRun("see "),
            // One spoiler with styled parts.
            RichRun("se", spoiler = true),
            RichRun("cr", bold = true, spoiler = true),
            RichRun("et", spoiler = true),
            RichRun(" and "),
            RichRun("more", spoiler = true),
        )
        assertEquals("see  spoiler  and  spoiler", RichRules.spokenHidden(runs, "spoiler"))
        assertEquals("spoiler", RichRules.spokenHidden(listOf(RichRun("x", spoiler = true)), "spoiler"))
        // A time beside it is read as a time, one inside it not at all.
        val times = listOf(RichRun("at "), RichRun("t:1", timestampMs = 1), RichRun("t:2", spoiler = true, timestampMs = 2))
        assertEquals("at <1> spoiler", RichRules.spokenHidden(times, "spoiler") { "<$it>" })
    }

    @Test
    fun aLinkOpensOnlyForTheFacadesSchemesAndItsOwnAddress() {
        val runs = blocks(
            block(
                BlockKind.Paragraph,
                0,
                // The text shown differs from the address: the address is what opens.
                span("bank.example", link = "https://evil.example/"),
                span("mail", link = "mailto:a@example.com"),
                span("plain http", link = "http://example.com/x"),
                span("js", link = "javascript:alert(1)"),
                span("intent", link = "intent://x#Intent;end"),
                span("file", link = "file:///etc/hosts"),
                span("upper", link = "HTTPS://EXAMPLE.COM/"),
                span("space", link = "https://example.com/a b"),
                span("bare", link = "https://"),
            ),
        ).single().runs
        assertEquals(
            listOf("https://evil.example/", "mailto:a@example.com", "http://example.com/x", null, null, null, "HTTPS://EXAMPLE.COM/", null, null),
            runs.map { it.link },
        )
        assertEquals("bank.example", runs[0].text)
        assertFalse(LinkRules.opens(null))
        assertFalse(LinkRules.opens("rocketchat://room?rid=x"))
    }

    @Test
    fun quotesNestAndAMentionOfTheUserStandsOut() {
        val out = blocks(
            block(BlockKind.Paragraph, 1, span("quoted")),
            block(BlockKind.Paragraph, 2, span("deeper")),
            block(
                BlockKind.Paragraph,
                0,
                span("@alice", mention = MentionRef(MentionKind.USER, "Alice")),
                span("@bob", mention = MentionRef(MentionKind.USER, "bob")),
                span("@all", mention = MentionRef(MentionKind.ALL, "all")),
                span("@here", mention = MentionRef(MentionKind.HERE, "here")),
                span("#general", mention = MentionRef(MentionKind.ROOM, "general")),
            ),
        )
        assertEquals(listOf(1, 2, 0), out.map { it.quoteDepth })
        assertEquals(
            listOf(MentionLook.ME, MentionLook.USER, MentionLook.EVERYONE, MentionLook.EVERYONE, MentionLook.ROOM),
            out[2].runs.map { it.mention },
        )
        // Signed in as someone else, alice is just another user.
        val other = blocks(block(BlockKind.Paragraph, 0, span("@alice", mention = MentionRef(MentionKind.USER, "alice"))), me = "carol")
        assertEquals(MentionLook.USER, other.single().runs.single().mention)
        // Copy text keeps the quote marks and list markers.
        assertEquals("> quoted\n> > deeper\n@alice@bob@all@here#general", RichRules.plain(out))
    }

    @Test
    fun aTimestampIsFormattedInTheDevicesZoneAndLocale() {
        val run = blocks(block(BlockKind.Paragraph, 0, span("fallback", timestampMs = 1_700_000_000_000))).single().runs.single()
        assertEquals("T1700000000000", run.text)
        // Without a time the span's own text stays.
        assertEquals("x", blocks(block(BlockKind.Paragraph, 0, span("x"))).single().runs.single().text)
    }

    @Test
    fun messagesOfOneAuthorCloseInTimeAreGroupedAsTheDesktopGroupsThem() {
        val rows = arrayOf(
            message("a", at(10, 0)),
            message("b", at(10, 4, 59)),
            // Five minutes after the previous one: a new group (Message_GroupingPeriod 300 s).
            message("c", at(10, 9, 59)),
            message("d", at(10, 10), by = "carol"),
            message("e", at(10, 10, 30), by = "carol", body = MessageBody.System(text("room_render.sys.uj"))),
            message("f", at(10, 11), by = "carol"),
            // An integration's alias is another author.
            message("g", at(10, 11, 30), author = author("carol", name = "Bot alias")),
        )
        val view = TimelineView.of(timeline(*rows), moscow)
        val grouped = view.items.filterIsInstance<TimelineItem.Message>().reversed().associate { it.row.id to it.grouped }
        assertEquals(mapOf("a" to false, "b" to true, "c" to false, "d" to false, "e" to false, "f" to false, "g" to false), grouped)
    }

    @Test
    fun daySeparatorsFollowTheZoneAndTheDividerBreaksAGroup() {
        val rows = arrayOf(
            // 23:59 and 00:01 in Moscow: two days, though one day in UTC.
            message("a", at(23, 59, day = 1)),
            message("b", at(0, 1)),
            message("c", at(0, 2)),
            message("d", at(0, 3)),
        )
        val view = TimelineView.of(timeline(*rows, divider = "c", more = true), moscow)
        // Newest first; the divider sits above its row, so right after it.
        assertEquals(
            listOf("m:d", "m:c", "unread:c", "m:b", "d:2026-12-02", "m:a", "d:2026-12-01", "top"),
            view.items.map { it.key },
        )
        val messages = view.items.filterIsInstance<TimelineItem.Message>().associate { it.row.id to it.grouped }
        assertEquals(mapOf("d" to true, "c" to false, "b" to false, "a" to false), messages)
        assertEquals(1, view.indexOf("c"))
        assertNull(view.indexOf("x"))
        // In UTC the same messages are one day.
        assertEquals(1, TimelineView.of(timeline(*rows), ZoneId.of("UTC")).items.count { it is TimelineItem.Day })
    }

    @Test
    fun dayLabelsAreTodayYesterdayOrTheDate() {
        val today = LocalDate.of(2026, 12, 2)
        assertEquals(DayLabel.TODAY, DayRules.label(today, today))
        assertEquals(DayLabel.YESTERDAY, DayRules.label(today.minusDays(1), today))
        assertEquals(DayLabel.DATE, DayRules.label(today.minusDays(2), today))
        assertEquals(DayLabel.DATE, DayRules.label(LocalDate.of(2025, 12, 2), today))
        // 00:30 on the 3rd in Moscow is still the 2nd in UTC.
        assertEquals(LocalDate.of(2026, 12, 3), DayRules.today(at(0, 30, day = 3), moscow))
        assertEquals(LocalDate.of(2026, 12, 2), DayRules.today(at(0, 30, day = 3), ZoneId.of("UTC")))
    }

    @Test
    fun theTopSaysWhatIsAboveTheOldestMessage() {
        val error = ErrorInfo(ErrorKind.Network, null)
        assertEquals(TopState.Loading, TimelineView.top(timeline(more = true, loading = true, error = error)))
        assertEquals(TopState.Failed(error), TimelineView.top(timeline(more = true, error = error)))
        assertEquals(TopState.More, TimelineView.top(timeline(more = true)))
        assertEquals(TopState.Start, TimelineView.top(timeline()))
        assertEquals("top", TimelineView.of(timeline(), moscow).items.single().key)
    }

    @Test
    fun savedRowsStandInForTheFirstPagesSpinner() {
        val error = ErrorInfo(ErrorKind.Network, null)
        // The first page loading: a spinner, also with a live message meanwhile.
        assertTrue(TimelineRules.loadingFirst(timeline(more = true, loading = true)))
        assertTrue(TimelineRules.loadingFirst(timeline(message("live", 1), more = true, loading = true)))
        // Saved rows while it loads: the rows, the top line says it loads.
        val saved = timeline(message("a", 1), message("b", 2), more = true, loading = true, saved = true)
        assertFalse(TimelineRules.loadingFirst(saved))
        assertEquals(TopState.Loading, TimelineView.top(saved))
        assertEquals(2, TimelineView.of(saved, moscow).messages)
        // Offline the page fails: the saved rows stay, the top line offers retry.
        val failed = timeline(message("a", 1), more = true, error = error, loaded = false, saved = true)
        assertFalse(TimelineRules.loadingFirst(failed))
        assertEquals(TopState.Failed(error), TimelineView.top(failed))
        // A thread's saved replies: the same rule.
        val info = ThreadInfo("P", message("P", 1), null, text("room_panel.thread"), 2u, FollowState.FOLLOWING, null)
        val thread = timeline(message("r1", 2), more = true, loading = true, thread = info, saved = true)
        assertFalse(TimelineRules.loadingFirst(thread))
        assertTrue(TimelineRules.loadingFirst(thread.copy(savedRows = false, rows = emptyList())))
        // Loaded, or an older page loading under the rows: no spinner either.
        assertFalse(TimelineRules.loadingFirst(timeline(message("a", 1), more = true)))
        assertFalse(TimelineRules.loadingFirst(timeline(message("a", 1), more = true, loading = true, loaded = true)))
    }

    @Test
    fun aRowsOtherPartsHaveTheirSentences() {
        assertNull(RowTexts.moreReactions(0u))
        assertEquals(text("mobile.room.more_reactions", "count" to "7"), RowTexts.moreReactions(7u))
        assertResolvable(RowTexts.moreReactions(7u)!!)
        assertResolvable(RowTexts.replies(3u))
        assertResolvable(RowTexts.reaction("👍", 2u, mine = true))
        assertResolvable(RowTexts.reaction(":party:", 1u, mine = false))
        val words = HiddenWords(password = true, waiting = true, oneLine = false)
        assertEquals(text("e2e.msg_locked"), RowTexts.placeholder(MessageBody.Encrypted(EncryptedReason.LOCKED), words))
        assertEquals(text("room_render.sys.rm"), RowTexts.placeholder(MessageBody.Removed, words))
        assertNull(RowTexts.placeholder(plain("x"), words))
        listOf(text("e2e.msg_locked"), text("room_render.sys.rm")).forEach(::assertResolvable)
        val failed = RowTexts.failed(Delivery.Failed(ErrorInfo(ErrorKind.Network, "dns")))
        assertEquals(listOf(text("room_timeline.not_sent"), text("errors.send_network")), failed)
        failed.forEach(::assertResolvable)
        assertTrue(RowTexts.failed(Delivery.Sending).isEmpty())
    }

    @Test
    fun whatTheCoreCutIsSaidOnTheRow() {
        // A text the core kept only the beginning of: a note under the body.
        val cut = message("c", 1L, body = cutRich(block(BlockKind.Paragraph, 0, span("start"))))
        assertEquals(text("room_render.text_cut"), RowTexts.textCut(cut.body))
        assertResolvable(RowTexts.textCut(cut.body)!!)
        assertNull(RowTexts.textCut(plain("whole")))
        assertNull(RowTexts.textCut(MessageBody.Encrypted(EncryptedReason.LOCKED)))
        assertTrue(RowTexts.hidden(cut).isEmpty())
        // Attachments the row does not list: one note with their count, after the attachments.
        val more = message("m", 1L, moreAttachments = 3u)
        assertEquals(listOf(text("room_render.attachments_hidden", "count" to 3L)), RowTexts.hidden(more))
        RowTexts.hidden(more).forEach(::assertResolvable)
        // A part too large to show (a file, a link preview, a block).
        val part = message("p", 1L, partHidden = true)
        assertEquals(listOf(text("room_render.part_hidden")), RowTexts.hidden(part))
        // Both, in the desktop's order; and nothing on an ordinary row.
        val both = message("b", 1L, moreAttachments = 1u, partHidden = true)
        assertEquals(
            listOf(text("room_render.attachments_hidden", "count" to 1L), text("room_render.part_hidden")),
            RowTexts.hidden(both),
        )
        RowTexts.hidden(both).forEach(::assertResolvable)
        assertTrue(RowTexts.hidden(message("o", 1L)).isEmpty())
    }
}
