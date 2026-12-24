package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.Attachment
import io.github.sokolcloud.rustket.ffi.AttachmentContent
import io.github.sokolcloud.rustket.ffi.BlockKind
import io.github.sokolcloud.rustket.ffi.FileMedia
import io.github.sokolcloud.rustket.ffi.MentionKind
import io.github.sokolcloud.rustket.ffi.MentionRef
import io.github.sokolcloud.rustket.ffi.RichText
import io.github.sokolcloud.rustket.ffi.TextBlock
import java.time.ZoneId
import java.util.Locale
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

object AttachmentFixtures {
    const val SERVER = "https://chat.example.com"

    fun richText(text: String) = RichText(listOf(block(BlockKind.Paragraph, 0, span(text))))

    fun image(
        name: String? = "cat.png",
        width: UInt? = 480u,
        height: UInt? = 360u,
        size: ULong? = 123_456u,
        caption: RichText? = null,
        depth: Int = 0,
        url: String = "$SERVER/file-upload/thumb-1/cat.png",
    ) = Attachment(
        depth.toUByte(),
        AttachmentContent.Image(url, "$SERVER/file-upload/1/cat.png", width, height, "image/png", size, name, caption),
    )

    fun file(
        name: String? = "report.pdf",
        media: FileMedia = FileMedia.OTHER,
        size: ULong? = 2_500_000u,
        caption: RichText? = null,
        depth: Int = 0,
    ) = Attachment(depth.toUByte(), AttachmentContent.File("$SERVER/file-upload/2/x", name, null, size, media, caption))

    fun quote(author: String = "bob", text: String? = "quoted", id: String? = "q1", depth: Int = 0, ts: Long? = 1_000L) = Attachment(
        depth.toUByte(),
        AttachmentContent.Quote(author, "$SERVER/avatar/bob", ts, text?.let(::richText), id),
    )

    fun card(title: String? = null, link: String? = null, author: String? = null, text: String? = null, depth: Int = 0) =
        Attachment(depth.toUByte(), AttachmentContent.Card(title, link, author, text?.let(::richText)))

    fun preview(url: String = "https://example.org/a", title: String? = "A page", description: String? = "About it", site: String? = "example.org") =
        Attachment(0u, AttachmentContent.LinkPreview(url, title, description, site))

    fun removed(depth: Int = 0) = Attachment(depth.toUByte(), AttachmentContent.Removed)
}

/** Each attachment to what is drawn, the nesting, a picture's place, sizes and the bounds of a row's texts. */
class AttachmentsTest {
    private fun shown(vararg a: Attachment): List<AttachmentNode> =
        MessageModels.of(message("m", 1, attachments = a.toList()), null).attachments

    private fun runsText(blocks: List<RichBlock>?) = blocks.orEmpty().joinToString("\n") { b -> b.runs.joinToString("") { it.text } }

    @Test
    fun eachKindToWhatIsDrawn() {
        val nodes = shown(
            AttachmentFixtures.image(caption = AttachmentFixtures.richText("look")),
            AttachmentFixtures.file(media = FileMedia.AUDIO, name = "song.mp3", size = 4_000_000u),
            AttachmentFixtures.file(media = FileMedia.VIDEO, name = "clip.mp4"),
            AttachmentFixtures.file(name = "report.pdf"),
            AttachmentFixtures.quote(),
            AttachmentFixtures.card(title = "Build", link = "https://ci.example.org/1", author = "CI", text = "passed"),
            AttachmentFixtures.preview(),
            AttachmentFixtures.removed(),
        )
        val picture = nodes[0].shown as Shown.Picture
        assertEquals(AttachmentFixtures.SERVER + "/file-upload/thumb-1/cat.png", picture.url)
        assertEquals("cat.png", picture.name)
        assertEquals(123_456L, picture.size)
        assertEquals("look", runsText(picture.caption))
        assertEquals(ImageBox(280, 210), picture.box)
        assertEquals(AttachmentFixtures.SERVER + "/file-upload/1/cat.png", picture.fullUrl)
        assertEquals(
            Shown.FileCard(AttachmentFixtures.SERVER + "/file-upload/2/x", "song.mp3", FileKind.AUDIO, 4_000_000L, "MP3", null),
            nodes[1].shown,
        )
        assertEquals(FileKind.VIDEO, (nodes[2].shown as Shown.FileCard).kind)
        assertEquals("PDF", (nodes[3].shown as Shown.FileCard).extension)
        val quote = nodes[4].shown as Shown.Quote
        assertEquals("bob", quote.author)
        assertEquals("q1", quote.messageId)
        assertEquals(1_000L, quote.tsMs)
        assertEquals("quoted", runsText(quote.text))
        val card = nodes[5].shown as Shown.Card
        assertEquals(Shown.Card("Build", "https://ci.example.org/1", "CI", card.text), card)
        assertEquals("passed", runsText(card.text))
        val named = AttachmentContent.Card("bank.example", "https://evil.example/", null, null, "evil.example")
        assertEquals("evil.example", (shown(Attachment(0u, named)).single().shown as Shown.Card).linkHost)
        val foreign = AttachmentContent.Quote("bob", null, null, null, null, "evil.example")
        assertEquals("evil.example", (shown(Attachment(0u, foreign)).single().shown as Shown.Quote).linkHost)
        assertNull(quote.linkHost)
        assertEquals(Shown.LinkPreview("https://example.org/a", "A page", "About it", "example.org"), nodes[6].shown)
        assertEquals(Shown.Removed, nodes[7].shown)
    }

    @Test
    fun fieldsTheServerLeftOutDrawNothingOfTheirOwn() {
        val nodes = shown(
            AttachmentFixtures.image(name = null, width = null, height = null, size = null),
            AttachmentFixtures.file(name = null, size = null),
            AttachmentFixtures.quote(author = "", text = null, id = null, ts = null),
            AttachmentFixtures.card(),
            AttachmentFixtures.preview(title = null, description = null, site = null),
            // An image without an address of this server is no picture to load.
            AttachmentFixtures.image(url = ""),
        )
        val picture = nodes[0].shown as Shown.Picture
        assertNull(picture.name)
        assertNull(picture.size)
        assertEquals(ImageBox(ImageBox.DEFAULT_W, ImageBox.DEFAULT_H), picture.box)
        assertEquals(Shown.FileCard(AttachmentFixtures.SERVER + "/file-upload/2/x", null, FileKind.OTHER, null, null, null), nodes[1].shown)
        assertEquals(Shown.Quote(null, AttachmentFixtures.SERVER + "/avatar/bob", null, null, null), nodes[2].shown)
        // The empty card is left out; the preview keeps its link.
        assertEquals(Shown.LinkPreview("https://example.org/a", null, null, null), nodes[3].shown)
        // Its original is still a file to download.
        assertEquals(AttachmentFixtures.SERVER + "/file-upload/1/cat.png", (nodes[4].shown as Shown.FileCard).url)
        assertEquals(5, nodes.size)
    }

    @Test
    fun linksOnlyOfTheSchemesTheAppOpens() {
        val nodes = shown(
            AttachmentFixtures.card(title = "x", link = "javascript:alert(1)"),
            AttachmentFixtures.preview(url = "intent://evil#Intent;end"),
            AttachmentFixtures.card(title = "y", link = "mailto:a@example.org"),
        )
        assertNull((nodes[0].shown as Shown.Card).link)
        assertNull((nodes[1].shown as Shown.LinkPreview).url)
        assertEquals("mailto:a@example.org", (nodes[2].shown as Shown.Card).link)
    }

    @Test
    fun nestedAttachmentsGoIntoTheirQuoteOrCard() {
        val nodes = shown(
            AttachmentFixtures.quote(id = "outer"),
            AttachmentFixtures.quote(id = "inner", depth = 1),
            AttachmentFixtures.image(depth = 2),
            AttachmentFixtures.file(depth = 1),
            // An empty card still holds what nests in it.
            AttachmentFixtures.card(),
            AttachmentFixtures.image(depth = 1),
            AttachmentFixtures.card(),
            AttachmentFixtures.image(),
            // A depth that skips a level goes into the nearest shallower one.
            AttachmentFixtures.quote(id = "skip"),
            AttachmentFixtures.removed(depth = 2),
        )
        assertEquals(4, nodes.size)
        val outer = nodes[0]
        assertEquals("outer", (outer.shown as Shown.Quote).messageId)
        assertEquals(2, outer.children.size)
        assertEquals("inner", (outer.children[0].shown as Shown.Quote).messageId)
        assertTrue(outer.children[0].children.single().shown is Shown.Picture)
        assertTrue(outer.children[1].shown is Shown.FileCard)
        assertNull(nodes[1].shown)
        assertTrue(nodes[1].children.single().shown is Shown.Picture)
        assertTrue(nodes[2].shown is Shown.Picture)
        assertEquals(Shown.Removed, nodes[3].children.single().shown)
    }

    @Test
    fun aPicturesPlaceComesFromAnyClaimedSize() {
        assertEquals(ImageBox(ImageBox.DEFAULT_W, ImageBox.DEFAULT_H), ImageBox.of(null, null))
        assertEquals(ImageBox(ImageBox.DEFAULT_W, ImageBox.DEFAULT_H), ImageBox.of(0, 100))
        assertEquals(ImageBox(ImageBox.DEFAULT_W, ImageBox.DEFAULT_H), ImageBox.of(-5, -5))
        // Never grown; at least the minimum.
        assertEquals(ImageBox(ImageBox.MIN, ImageBox.MIN), ImageBox.of(1, 1))
        assertEquals(ImageBox(100, 50), ImageBox.of(100, 50))
        // A sensible thumbnail fits the width.
        assertEquals(ImageBox(280, 210), ImageBox.of(480, 360))
        // Extreme shapes stay within the bounds.
        assertEquals(ImageBox(ImageBox.MIN, ImageBox.MAX_H), ImageBox.of(1, 1_000_000_000))
        assertEquals(ImageBox(ImageBox.MAX_W, ImageBox.MIN), ImageBox.of(1_000_000_000, 1))
        assertEquals(ImageBox(ImageBox.MAX_W, ImageBox.MAX_W), ImageBox.of(Long.MAX_VALUE, Long.MAX_VALUE))
        for (w in listOf(1L, 7L, 480L, 10_000L, Long.MAX_VALUE)) {
            for (h in listOf(1L, 3L, 360L, 10_000L, Long.MAX_VALUE)) {
                val b = ImageBox.of(w, h)
                assertTrue("$w×$h", b.widthDp in ImageBox.MIN..ImageBox.MAX_W && b.heightDp in ImageBox.MIN..ImageBox.MAX_H)
            }
        }
    }

    @Test
    fun sizesInTheUsersUnits() {
        val names = mapOf(
            "room_panel.size_b" to "Б",
            "room_panel.size_kb" to "КБ",
            "room_panel.size_mb" to "МБ",
            "room_panel.size_gb" to "ГБ",
        )
        val ru = Locale.forLanguageTag("ru")
        fun f(bytes: Long, locale: Locale = ru) = FileSizes.format(bytes, locale) { names.getValue(it.key) }
        assertEquals("0 Б", f(0))
        assertEquals("1023 Б", f(1023))
        assertEquals("1,0 КБ", f(1024))
        assertEquals("2,4 МБ", f(2_500_000))
        assertEquals("121 КБ", f(123_456))
        assertEquals("2.4 МБ", f(2_500_000, Locale.US))
        assertEquals("5120 ГБ", f(5L shl 40))
        assertEquals("0 Б", f(-1))
        FileSizes.Unit.entries.forEach { assertResolvable(text(it.key)) }
        assertEquals("AB", AttachmentRules.extension("x.ab"))
        assertNull(AttachmentRules.extension("noext"))
        assertNull(AttachmentRules.extension(".hidden"))
        assertNull(AttachmentRules.extension("dot."))
        assertNull(AttachmentRules.extension("a.verylongextension"))
    }

    @Test
    fun aRowsTextsAreBoundedHoweverLargeTheyArrive() {
        // A body at the facade's 256 KiB: a bounded prefix that ends with "…".
        val huge = "a".repeat(256 * 1024)
        val row = message("m", 1, body = rich(block(BlockKind.Paragraph, 0, span(huge))))
        val body = MessageModels.of(row, null).body!!
        val drawn = body.sumOf { b -> b.runs.sumOf { it.text.length } }
        assertTrue(drawn <= TextBudget.BODY)
        assertEquals(RichRules.ELLIPSIS, body.last().runs.last().text)
        // Thousands of empty lines cost too.
        val lines = Array(20_000) { TextBlock(BlockKind.Paragraph, 0u, emptyList()) }
        val many = MessageModels.of(message("n", 1, body = rich(*lines)), null).body!!
        assertTrue(many.size <= TextBudget.BODY / TextBudget.BLOCK_COST + 1)
        // A caption at the limit in each of the most attachments: their texts share one bound.
        val caption = AttachmentFixtures.richText("c".repeat(256 * 1024))
        val heavy = MessageModels.of(message("h", 1, attachments = List(32) { AttachmentFixtures.image(caption = caption) }), null)
        val captions = heavy.attachments.sumOf { node -> (node.shown as Shown.Picture).caption.orEmpty().sumOf { b -> b.runs.sumOf { it.text.length } } }
        assertTrue(captions <= TextBudget.ATTACHMENTS + 32)
        assertEquals(32, heavy.attachments.size)
        // A surrogate pair is never split.
        val emoji = "😀".repeat(10)
        val budget = TextBudget(5)
        assertEquals(4, budget.cut(emoji))
    }

    @Test
    fun timestampsAreFormattedWhereTheyAreDrawnAndMentionsOfTheUserStandOut() {
        val body = rich(
            block(
                BlockKind.Paragraph,
                0,
                span("2026-01-01T00:00:00Z", timestampMs = 1_000L),
                span("@alice", mention = MentionRef(MentionKind.USER, "alice")),
            ),
        )
        val runs = MessageModels.of(message("m", 1, body = body), "alice").body!!.single().runs
        assertEquals(1_000L, runs[0].timestampMs)
        assertEquals(MentionLook.ME, runs[1].mention)
        // The full conversion (copy text) still formats in place.
        val full = RichRules.blocks(body.text, "alice") { "T$it" }
        assertEquals("T1000", full.single().runs[0].text)
        assertNull(full.single().runs[0].timestampMs)
    }

    @Test
    fun aCutDescriptionEndsWithAnEllipsisAndASpentBudgetDrawsNone() {
        val long = "d".repeat(TextBudget.ATTACHMENTS + 100)
        val cut = (shown(AttachmentFixtures.preview(description = long)).single().shown as Shown.LinkPreview).description!!
        assertEquals("d".repeat(TextBudget.ATTACHMENTS) + RichRules.ELLIPSIS, cut)
        // A caption before it took the whole budget: no empty line.
        val caption = AttachmentFixtures.richText("c".repeat(TextBudget.ATTACHMENTS * 2))
        val nodes = shown(AttachmentFixtures.image(caption = caption), AttachmentFixtures.preview())
        assertNull((nodes[1].shown as Shown.LinkPreview).description)
        assertEquals("About it", (shown(AttachmentFixtures.preview()).single().shown as Shown.LinkPreview).description)
    }

    @Test
    fun aSizeNoCountCanHoldIsNoSize() {
        val nodes = shown(AttachmentFixtures.file(size = ULong.MAX_VALUE), AttachmentFixtures.image(size = Long.MAX_VALUE.toULong() + 1u))
        assertNull((nodes[0].shown as Shown.FileCard).size)
        assertNull((nodes[1].shown as Shown.Picture).size)
        assertEquals(Long.MAX_VALUE, AttachmentRules.size(Long.MAX_VALUE.toULong()))
    }

    @Test
    fun copyTextIsBuiltWithoutTheFormatsAndFormattedAfter() {
        val body = rich(block(BlockKind.Paragraph, 0, span("at "), span("2026-01-01T00:00:00Z", timestampMs = 1_000L)))
        val blocks = RichRules.unformatted(body.text, null)
        assertEquals(1_000L, blocks.single().runs[1].timestampMs)
        assertEquals("at T1000", RichRules.plain(blocks) { "T$it" })
        assertEquals("at 2026-01-01T00:00:00Z", RichRules.plain(blocks))
    }

    @Test
    fun aCustomEmojiKeepsItsPlaceWhileItsPictureLoads() {
        assertEquals(ReactionGlyph.TEXT, ReactionRules.glyph(hasPicture = false, loaded = false, failed = false))
        assertEquals(ReactionGlyph.BLANK, ReactionRules.glyph(hasPicture = true, loaded = false, failed = false))
        assertEquals(ReactionGlyph.PICTURE, ReactionRules.glyph(hasPicture = true, loaded = true, failed = false))
        assertEquals(ReactionGlyph.TEXT, ReactionRules.glyph(hasPicture = true, loaded = false, failed = true))
    }

    @Test
    fun aQuoteKeepsTheIdItsTapShowsAndNoneWhenItNamesNoMessage() {
        // A tap shows the quoted message where it lives (AppCore.showMessage), whether loaded or not.
        val named = AttachmentRules.tree(listOf(AttachmentFixtures.quote(id = "far"))) { AttachmentRules.shown(it, null, TextBudget(100)) }
        val none = AttachmentRules.tree(listOf(AttachmentFixtures.quote(id = ""))) { AttachmentRules.shown(it, null, TextBudget(100)) }
        assertEquals("far", (named.single().shown as Shown.Quote).messageId)
        assertNull((none.single().shown as Shown.Quote).messageId)
    }

    @Test
    fun aViewKeepsEachRowsModel() {
        val row = message("m", 1, attachments = listOf(AttachmentFixtures.image()))
        val view = TimelineView.of(timeline(row), ZoneId.of("UTC"))
        val item = view.items.filterIsInstance<TimelineItem.Message>().single()
        assertTrue(item.model.attachments.single().shown is Shown.Picture)
    }
}
