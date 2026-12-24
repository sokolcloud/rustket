package io.github.sokolcloud.rustket.app

import androidx.compose.material3.lightColorScheme
import androidx.compose.ui.text.LinkAnnotation
import io.github.sokolcloud.rustket.ffi.BlockKind
import io.github.sokolcloud.rustket.ffi.MentionKind
import io.github.sokolcloud.rustket.ffi.MentionRef
import io.github.sokolcloud.rustket.ffi.TextBlock
import io.github.sokolcloud.rustket.ui.linkedRuns
import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** How much of a row's texts is laid out, in characters and in lines, and "Show more". */
class RowTextsTest {
    /** `mobile/rules/row-texts.json`, written for the iPhone's rows too (docs/mobile.md, "Rule tables"). */
    private val table by lazy { RuleTable("row-texts.json", "texts") }

    /** The characters each block keeps, without the "…" of a cut one. */
    private fun kept(blocks: List<RichBlock>): List<Long> =
        blocks.map { b -> b.runs.filterNot { it.text == RichRules.ELLIPSIS }.sumOf { it.text.length }.toLong() }

    @Test
    fun howMuchOfARowsTextsIsDrawn() = table.run("texts") { case ->
        val opened = case.bool("opened")
        val blocks = case.list("blocks").map { block ->
            val pieces = (block as? Json.Array ?: RuleTable.unknown("block", block)).items.flatMap { piece ->
                JsonMembers(piece, "piece").run {
                    val text = text("text").repeat(long("times").toInt())
                    val one = when (val kind = text("as")) {
                        "text" -> span(text)
                        "link" -> span(text, link = "https://example.com")
                        "host" -> span(text, namesHost = true)
                        "mention" -> span(text, mention = MentionRef(MentionKind.USER, text.drop(1)))
                        "spoiler" -> span(text, spoiler = true)
                        "time" -> span(text, timestampMs = 1_000L)
                        else -> RuleTable.unknown("as", kind)
                    }
                    List(long("spans").toInt()) { one }.also { end() }
                }
            }
            block(BlockKind.Paragraph, 0, *pieces.toTypedArray())
        }
        val body = rich(*blocks.toTypedArray())
        val wanted = case.list("kept").map { (it as? Json.Number ?: RuleTable.unknown("number", it)).text.toLong() } to case.bool("cut")
        val given = when (val place = case.text("place")) {
            "body" -> MessageModels.of(message("m", 1, body = body), null, opened).let { kept(it.body!!) to it.bodyCut }
            "attachments" -> {
                val quote = AttachmentFixtures.quote().let { q ->
                    q.copy(content = (q.content as io.github.sokolcloud.rustket.ffi.AttachmentContent.Quote).copy(text = body.text))
                }
                MessageModels.of(message("m", 1, attachments = listOf(quote)), null, opened).let {
                    kept((it.attachments.single().shown as Shown.Quote).text!!) to it.attachmentsCut
                }
            }
            else -> RuleTable.unknown("place", place)
        }
        wanted to given
    }

    /** The host beside a link is drawn wherever something of its label is, right behind it. */
    @Test
    fun theHostStaysWithItsLabel() {
        val link = "https://evil.example/"
        val host = span(" (evil.example)", namesHost = true)
        val body = rich(block(BlockKind.Paragraph, 0, span("a".repeat(100)), span("https://", link = link), span("b".repeat(200), bold = true, link = link), host, span(" end")))
        for (left in 0..500) {
            val runs = RichRules.bounded(body.text, null, TextBudget(left)).single().runs
            val label = runs.indexOfLast { it.link != null }
            assertEquals("$left", label >= 0, runs.any { it.namesHost })
            if (label >= 0) assertTrue("$left", runs[label + 1].namesHost)
        }
    }

    /** A long label has its host before it: without room for the host nothing of the two is drawn. */
    @Test
    fun aHostBeforeItsLinkIsWholeOrGone() {
        val host = span("(evil.example) ", namesHost = true)
        val body = rich(block(BlockKind.Paragraph, 0, span("docs", link = "https://a.example/"), host, span("b".repeat(200), link = "https://evil.example/")))
        for (left in 0..400) {
            val runs = RichRules.bounded(body.text, null, TextBudget(left)).single().runs
            val hosts = runs.filter { it.namesHost }
            assertTrue("$left", hosts.all { it.text == host.text })
            if (runs.any { it.link == "https://evil.example/" }) assertEquals("$left", 1, hosts.size)
            if (left >= 84) assertEquals("$left", "docs", runs.first().text)
        }
    }

    private fun lines(blocks: List<RichBlock>) = blocks.sumOf { b -> 1 + b.runs.sumOf { r -> r.text.count { it == '\n' } } }

    @Test
    fun lineBreaksCostLikeBlocks() {
        val breaks = "\n".repeat(12_000)
        // In a quoted paragraph, in a code block inside a quote, and in an attachment's code block.
        for (kind in listOf(BlockKind.Paragraph, BlockKind.Code(null))) {
            val model = MessageModels.of(message("m", 1, body = rich(block(kind, 1, span(breaks)))), null)
            assertEquals("$kind", 300, lines(model.body!!))
            assertEquals(MorePlace.BODY, model.more)
        }
        val model = MessageModels.of(message("m", 1, attachments = listOf(AttachmentFixtures.quote(text = breaks))), null)
        assertEquals(200, lines((model.attachments.single().shown as Shown.Quote).text!!))
        assertEquals(MorePlace.ATTACHMENTS, model.more)
    }

    @Test
    fun aHundredLinesStayWhole() {
        val text = List(100) { "x".repeat(80) }.joinToString("\n")
        val one = MessageModels.of(message("m", 1, body = plain(text)), null)
        assertEquals(text, one.body!!.single().runs.single().text)
        assertNull(one.more)
        for (place in MorePlace.entries) assertFalse(one.endsShort(place))
    }

    @Test
    fun aCutMessageOpens() {
        val text = List(1_000) { "line $it" }.joinToString("\n")
        val row = message("m", 1, body = plain(text))
        val cut = MessageModels.of(row, null)
        assertEquals(MorePlace.BODY, cut.more)
        for (place in MorePlace.entries) assertNull(MessageModels.cutNote(row, cut, place))
        val opened = MessageModels.of(row, null, opened = true)
        assertEquals(text, opened.body!!.single().runs.single().text)
        assertNull(opened.more)
        for (place in MorePlace.entries) assertNull(MessageModels.cutNote(row, opened, place))
        // One too long for that too: no button that does nothing, but the row says it is not all.
        val longer = message("n", 1, body = plain("\n".repeat(12_000)))
        val end = MessageModels.of(longer, null, opened = true)
        assertNull(end.more)
        assertEquals("room_render.text_cut", MessageModels.cutNote(longer, end, MorePlace.BODY)!!.key)
        assertNull(MessageModels.cutNote(longer, end, MorePlace.ATTACHMENTS))
    }

    @Test
    fun theNoteStandsUnderTheTextThatEndsShort() {
        val row = message("m", 1, body = plain("Build failed"), attachments = listOf(AttachmentFixtures.quote(text = "x".repeat(50_000))))
        val end = MessageModels.of(row, null, opened = true)
        assertNull(MessageModels.cutNote(row, end, MorePlace.BODY))
        assertEquals("room_render.text_cut", MessageModels.cutNote(row, end, MorePlace.ATTACHMENTS)!!.key)
        // What the core cut is the body.
        val core = message("n", 1, body = cutRich(block(BlockKind.Paragraph, 0, span("a"))))
        val model = MessageModels.of(core, null)
        assertEquals("room_render.text_cut", MessageModels.cutNote(core, model, MorePlace.BODY)!!.key)
        assertNull(MessageModels.cutNote(core, model, MorePlace.ATTACHMENTS))
    }

    private fun drawn(runs: List<RichRun>, revealed: Boolean, onReveal: () -> Unit = {}) =
        linkedRuns(runs, revealed, "Spoiler", lightColorScheme(), onReveal, { "at $it" }, {}, { _, _ -> })

    @Test
    fun aRowHasFewLinks() {
        // Each link of a text costs the layout work for all of them.
        val kinds = mapOf(
            "link" to span("a", link = "https://example.com"),
            "mention" to span("a", mention = MentionRef(MentionKind.USER, "a")),
            "spoiler" to span("a", spoiler = true),
            "spoiler with a link" to span("a", spoiler = true, link = "https://example.com"),
        )
        for ((name, one) in kinds) {
            val many = rich(block(BlockKind.Paragraph, 0, *Array(8_180) { one }))
            for ((opened, most) in listOf(false to 300, true to 1_200)) {
                val model = MessageModels.of(message("m", 1, body = many), null, opened)
                val runs = model.body!!.single().runs
                assertTrue("$name: ${runs.size}", runs.size <= most)
                assertTrue(name, model.bodyCut)
                for (revealed in listOf(false, true)) {
                    val text = drawn(runs, revealed)
                    assertTrue(name, text.getLinkAnnotations(0, text.length).size <= most)
                }
            }
        }
    }

    @Test
    fun aRowHasFewStyledRuns() {
        // The layout's work grows with the square of the changes of style.
        val many = rich(block(BlockKind.Paragraph, 0, *Array(12_000) { span("a", bold = it % 2 == 0, code = it % 2 == 1) }))
        for ((opened, most) in listOf(false to 1_350, true to 5_350)) {
            val model = MessageModels.of(message("m", 1, body = many), null, opened)
            val runs = model.body!!.single().runs
            assertTrue("${runs.size}", runs.size <= most)
            assertTrue(model.bodyCut)
            assertTrue(drawn(runs, revealed = false).spanStyles.size <= 2 * most)
        }
        // An ordinary message of 5000 characters with 300 styled parts stays whole.
        val parts = List(600) { span("x".repeat(if (it % 2 == 0) 11 else 6), bold = it % 2 == 1) }
        val model = MessageModels.of(message("n", 1, body = rich(block(BlockKind.Paragraph, 0, *parts.toTypedArray()))), null)
        assertEquals(600, model.body!!.single().runs.size)
        assertNull(model.more)
    }

    @Test
    fun aHiddenSpoilerIsOneLink() {
        val runs = listOf(
            RichRun("before "),
            RichRun("one ", spoiler = true),
            RichRun("two ", spoiler = true, bold = true),
            RichRun("three", spoiler = true, link = "https://example.com"),
            RichRun(" between "),
            RichRun("4", spoiler = true, timestampMs = 4L),
        )
        var shown = 0
        val hidden = drawn(runs, revealed = false) { shown++ }
        assertEquals("before one two three between at 4", hidden.text)
        val links = hidden.getLinkAnnotations(0, hidden.length)
        assertEquals(listOf("one two three", "at 4"), links.map { hidden.text.substring(it.start, it.end) })
        for (l in links) (l.item as LinkAnnotation.Clickable).let { it.linkInteractionListener!!.onClick(it) }
        assertEquals(2, shown)
        // No part of it is in its own colours before it is shown.
        val colors = lightColorScheme()
        val covered = hidden.spanStyles.filter { s -> links.any { s.start >= it.start && s.end <= it.end } }
        assertTrue(covered.isNotEmpty() && covered.all { it.item.background == colors.onSurfaceVariant && it.item.color == colors.onSurfaceVariant })
        // Shown, its link is one again.
        val open = drawn(runs, revealed = true)
        assertEquals(listOf("three"), open.getLinkAnnotations(0, open.length).map { open.text.substring(it.start, it.end) })
    }

    @Test
    fun aPreviewsLongDescriptionOffersNothingMore() {
        // A few lines of it are drawn whatever is kept; one left out whole does.
        val long = MessageModels.of(message("m", 1, attachments = listOf(AttachmentFixtures.preview(description = "d".repeat(9_000)))), null)
        assertNull(long.more)
        val after = listOf(AttachmentFixtures.quote(text = "c".repeat(TextBudget.ATTACHMENTS)), AttachmentFixtures.preview())
        assertEquals(MorePlace.ATTACHMENTS, MessageModels.of(message("m", 1, attachments = after), null).more)
        // Also when the text before it took all there is and is whole itself.
        val whole = AttachmentFixtures.quote(text = "c".repeat(TextBudget.ATTACHMENTS - TextBudget.BLOCK_COST))
        assertNull(MessageModels.of(message("m", 1, attachments = listOf(whole)), null).more)
        assertEquals(MorePlace.ATTACHMENTS, MessageModels.of(message("m", 1, attachments = listOf(whole, AttachmentFixtures.preview())), null).more)
    }

    @Test
    fun manyEmptyBlocksStayBounded() {
        val lines = Array(20_000) { TextBlock(BlockKind.Paragraph, 0u, emptyList()) }
        assertEquals(1_200, MessageModels.of(message("n", 1, body = rich(*lines)), null, opened = true).body!!.size)
    }

    /**
     * No row asks for or fixes a height of its text: Compose refuses a fixed height a constraint
     * cannot hold. The emulator lays a tall quote out (`TallRowsTest`), by hand; this holds always.
     */
    @Test
    fun noIntrinsicSizeInARow() {
        for (name in listOf("MessageRow.kt", "Attachments.kt", "FileCards.kt", "Calls.kt")) {
            val rel = "src/main/kotlin/io/github/sokolcloud/rustket/ui/$name"
            val file = listOf(File(rel), File("app/$rel")).first { it.isFile }
            val code = SourceGuard.stripComments(file.readText())
            for (banned in listOf("IntrinsicSize", "fillMaxHeight", "IntrinsicHeight")) assertFalse("$banned in $name", code.contains(banned))
            if (name == "MessageRow.kt") assertTrue(code.contains("block.quoteDepth.coerceAtMost(RichRules.MAX_INDENT)"))
        }
    }
}
