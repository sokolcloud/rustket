package io.github.sokolcloud.rustket.app

import androidx.compose.material3.isInputValid
import androidx.compose.material3.lightColorScheme
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import io.github.sokolcloud.rustket.ffi.Abilities
import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.AccountSnapshot
import io.github.sokolcloud.rustket.ffi.Connection
import io.github.sokolcloud.rustket.ffi.Delivery
import io.github.sokolcloud.rustket.ffi.EncryptedReason
import io.github.sokolcloud.rustket.ffi.Encryption
import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FileMedia
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.Me
import io.github.sokolcloud.rustket.ffi.MessageBody
import io.github.sokolcloud.rustket.ffi.MessageRow
import io.github.sokolcloud.rustket.ffi.PresenceStatus
import io.github.sokolcloud.rustket.ffi.PushState
import io.github.sokolcloud.rustket.ffi.PushStatus
import io.github.sokolcloud.rustket.ffi.ReactionStub
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.UnsentMark
import io.github.sokolcloud.rustket.ffi.WaitReason
import io.github.sokolcloud.rustket.ffi.SendAvailability
import io.github.sokolcloud.rustket.ffi.SyncStatus
import io.github.sokolcloud.rustket.ffi.TextValue
import io.github.sokolcloud.rustket.ui.Brand
import io.github.sokolcloud.rustket.ui.DarkColors
import io.github.sokolcloud.rustket.ui.LightColors
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** What a screen reader is told and what the keys of a hardware keyboard do (`app/Accessibility.kt`). */
class AccessibilityTest {
    @Test
    fun aFieldsHintIsSaidOnceSomethingIsTyped() {
        assertNull(SpokenRules.hint("", "Search messages"))
        assertEquals("Search messages", SpokenRules.hint("a", "Search messages"))
        // A blank is typed text: the placeholder is gone.
        assertEquals("Search messages", SpokenRules.hint(" ", "Search messages"))
    }

    @Test
    fun nothingIsSaidOfABlankText() {
        for (blank in listOf("", " ", "\n\t")) assertNull(SpokenRules.said(blank))
        assertEquals("Copied", SpokenRules.said(" Copied\n"))
    }

    @Test
    fun aRowSaysWhoAndWhenOnlyWhereItsHeaderDoesNot() {
        fun label(author: String, grouped: Boolean, nameStop: Boolean = true) = SpokenRules.rowLabel(author, "12:30", grouped, nameStop)
        assertEquals("Bob, 12:30", label("Bob", grouped = true))
        // The header's time is read with the row, its name is a stop of its own.
        assertEquals("Bob", label("Bob", grouped = false))
        // A name without a tap is read with the row: not twice.
        assertNull(label("Bob", grouped = false, nameStop = false))
        assertEquals("Bob, 12:30", label("Bob", grouped = true, nameStop = false))
        assertEquals("12:30", label(" ", grouped = true))
        assertNull(label("", grouped = false))
    }

    @Test
    fun aCallsCardSaysItsStateAndWhoJoined() {
        assertEquals("Call ongoing, 3 joined, Alice, Bob", SpokenRules.callCard("Call ongoing", "3 joined", listOf("Alice", " ", "Bob")))
        assertEquals("Call ended", SpokenRules.callCard("Call ended", null, emptyList()))
        // Its button: which of the calls in the room.
        assertEquals("Join, Alice, 12:30", SpokenRules.menuTitle("Join", SpokenRules.rowLabel("Alice", "12:30", grouped = true, nameStop = false).orEmpty()))
    }

    /** A screen reader's double tap on "Delete anyway" that is still off may arrive as a touch: it waits again, once. */
    @Test
    fun aDoubleTapThatCameTooEarlyDoesNotHoldTheButtonBackForEver() {
        val gate = ConfirmGate()
        val wait = ConfirmGate.DEFAULT_DELAY_MS
        gate.shown(1u, 0)
        gate.touched(wait - 1)
        assertFalse(gate.acceptEnabled(1u, wait))
        // The next one, a wait later: its own touch changes nothing any more.
        gate.touched(2 * wait - 1)
        assertTrue(gate.acceptEnabled(1u, 2 * wait - 1))
    }

    @Test
    fun aMenuSaysWhoseMessageItIs() {
        assertEquals("More, Bob", SpokenRules.menuTitle("More", "Bob"))
        assertEquals("More", SpokenRules.menuTitle("More", " "))
    }

    private val hidden = HiddenWords(password = true, waiting = false, oneLine = false)

    private fun shown(row: MessageRow, spoiler: String? = "SPOILER", instead: String? = null): String {
        val model = MessageModels.of(row, null)
        return SpokenRules.shownRow("Bob", instead, row.body, model.body, model.attachments, spoiler, hidden, { "<$it>" }) { t: LocalizedText ->
            assertResolvable(t)
            t.key + t.args.joinToString("") { a -> "/" + (a.value as io.github.sokolcloud.rustket.ffi.TextValue.Text).value }
        }
    }

    @Test
    fun aRowTheScreenWentToIsSaidAsItIsShown() {
        val rich = { b: List<RichBlock> ->
            SpokenRules.shownRow("Bob", null, plain("x"), b, emptyList(), "SPOILER", hidden, { "<$it>" }) { it.key }
        }
        assertEquals("Bob: hello", shown(message("m", 1, body = plain("hello"))))
        // Never a hidden spoiler; a time as a time.
        val secret = listOf(
            RichBlock(RichKind.Paragraph, 0, listOf(RichRun("it is "), RichRun("secret", spoiler = true))),
            RichBlock(RichKind.Paragraph, 0, listOf(RichRun("at "), RichRun("t:5", timestampMs = 5))),
        )
        assertEquals("Bob: it is  SPOILER at <5>", rich(secret))
        // One the user revealed is read.
        assertEquals("Bob: it is secret at <5>", SpokenRules.shownRow("Bob", null, plain("x"), secret, emptyList(), null, hidden, { "<$it>" }) { it.key })
        // What is no text.
        assertEquals("Bob: room_render.sys.rm", shown(message("m", 1, body = MessageBody.Removed)))
        assertEquals("Bob: joined", SpokenRules.shownRow("Bob", null, MessageBody.System(text("k")), null, emptyList(), "S", hidden, { "" }) { "joined" })
        for (reason in EncryptedReason.entries) {
            val body = MessageBody.Encrypted(reason)
            assertEquals("Bob: " + RowTexts.placeholder(body, hidden)!!.key, shown(message("m", 1, body = body)))
        }
        // A collapsed row: its line and nothing of the message.
        assertEquals("Bob: ignored", shown(message("m", 1, body = plain("hello")), instead = "ignored"))
        assertEquals("hello", SpokenRules.shownRow(" ", "hello", plain("x"), null, emptyList(), null, hidden, { "" }) { it.key })
    }

    @Test
    fun aRowWithoutTextIsSaidByItsFirstAttachment() {
        fun of(vararg a: io.github.sokolcloud.rustket.ffi.Attachment) = shown(message("m", 1, body = plain(""), attachments = a.toList()))
        val f = AttachmentFixtures
        assertEquals("Bob: cat.png", of(f.image()))
        assertEquals("Bob: preview.image", of(f.image(name = null)))
        assertEquals("Bob: my cat", of(f.image(caption = f.richText("my cat"))))
        assertEquals("Bob: report.pdf", of(f.file(), f.image()))
        assertEquals("Bob: preview.file", of(f.file(name = null)))
        assertEquals("Bob: preview.audio", of(f.file(name = null, media = FileMedia.AUDIO)))
        assertEquals("Bob: preview.video", of(f.file(name = null, media = FileMedia.VIDEO)))
        assertEquals("Bob: room_composer.quoting/alice", of(f.quote(author = "alice")))
        assertEquals("Bob: room_composer.format.quote", of(f.quote(author = "")))
        assertEquals("Bob: A page", of(f.preview()))
        assertEquals("Bob: Build", of(f.card(title = "Build")))
        assertEquals("Bob: room_render.file_removed", of(f.removed()))
        // With a text the attachment is not said.
        assertEquals("Bob: look", shown(message("m", 1, body = plain("look"), attachments = listOf(f.image()))))
    }

    @Test
    fun theOwnReactionIsFoundAsTheMenuGaveIt() {
        fun r(key: String, emoji: String, mine: Boolean, image: String? = null) = ReactionStub(key, emoji, image, 2u, mine)
        val mine = r(":+1:", "👍", mine = true)
        assertEquals(mine, SpokenRules.ownReaction("👍", listOf(r(":clap:", "👏", mine = true), mine)))
        // Another's, another one, or none yet.
        assertNull(SpokenRules.ownReaction("👍", listOf(r(":+1:", "👍", mine = false))))
        assertNull(SpokenRules.ownReaction("👍", listOf(r(":clap:", "👏", mine = true))))
        assertNull(SpokenRules.ownReaction("👍", emptyList()))
    }

    @Test
    fun aFailureIsSaidWhenItHappensHereAndOnce() {
        assertTrue(SpokenRules.failedNow(before = false, after = true))
        // It was there when the card came into view, is there still, or is gone.
        assertFalse(SpokenRules.failedNow(before = null, after = true))
        assertFalse(SpokenRules.failedNow(before = true, after = true))
        for (before in listOf(null, true, false)) assertFalse(SpokenRules.failedNow(before, after = false))

        val old = FailureWatch()
        assertFalse(old.next(true))
        // A second failure right after a try, with nothing seen in between.
        assertTrue(old.tried(1))
        assertTrue(old.next(true))
        assertFalse(old.tried(1))
        assertFalse(old.next(true))

        val fresh = FailureWatch(tries = 3)
        assertFalse(fresh.tried(3))
        assertFalse(fresh.next(false))
        assertTrue(fresh.next(true))
        assertFalse(fresh.next(true))
        // Tried again, seen running, failed again.
        assertTrue(fresh.tried(4))
        assertFalse(fresh.next(false))
        assertTrue(fresh.next(true))
        // A try before anything was seen says nothing of an old failure.
        val unseen = FailureWatch()
        assertTrue(unseen.tried(1))
        assertFalse(unseen.next(true))
    }

    @Test
    fun ofSeveralCardsOfOneFileTheOneTriedSaysTheFailure() {
        val voices = FailureVoices()
        val file = FileRef("s", "/f", "report.pdf")
        val quoted = file.copy(name = null)
        val card = FailureWatch()
        val quote = FailureWatch()
        // Nobody tried here.
        assertFalse(voices.take(file, card))
        voices.tried(file, card)
        assertFalse(voices.take(quoted, quote))
        assertTrue(voices.take(file, card))
        assertFalse(voices.take(file, card))
        // Then the other one; another file and another server are their own.
        voices.tried(file, card)
        voices.tried(quoted, quote)
        voices.tried(FileRef("s", "/g", null), card)
        voices.tried(FileRef("t", "/f", null), card)
        assertFalse(voices.take(file, card))
        assertTrue(voices.take(quoted, quote))
        assertTrue(voices.take(FileRef("s", "/g", null), card))
        assertTrue(voices.take(FileRef("t", "/f", null), card))
        // The card tried is gone (a rotation): whichever shows the file, once.
        voices.tried(file, card)
        voices.gone(file, quote)
        assertFalse(voices.take(file, quote))
        voices.gone(file, card)
        assertTrue(voices.take(file, quote))
        assertFalse(voices.take(file, quote))
        voices.gone(file, card)
        assertFalse(voices.take(file, card))
    }

    @Test
    fun aSentFormsFieldsKeepTheirPlaceForAKeyboardAndAReader() {
        for (keyboard in listOf(false, true)) for (reader in listOf(false, true)) {
            assertTrue(SubmitRules.fieldEnabled(busy = false, keyboard, reader))
            assertEquals(keyboard || reader, SubmitRules.fieldEnabled(busy = true, keyboard, reader))
        }
    }

    @Test
    fun aReadersSoftKeyboardIsNotOpenedByAField() {
        // Read-only, and then not, opens it as a requested focus does.
        assertTrue(SubmitRules.fieldReadOnly(busy = true, reader = false))
        assertFalse(SubmitRules.fieldReadOnly(busy = true, reader = true))
        assertFalse(SubmitRules.fieldReadOnly(busy = false, reader = false))
        val now = 200L
        val long = SubmitRules.PRESSED_MS + 1
        for ((reader, pressedMsAgo, keyboard, field) in listOf(
            // A finger: no field, whatever was pressed before.
            listOf(false, null, false, false),
            listOf(false, now, false, false),
            // A keyboard alone.
            listOf(false, null, true, true),
            listOf(false, long, true, true),
            // A screen reader alone puts the app into the keyboard's mode.
            listOf(true, null, true, false),
            listOf(true, null, false, false),
            // With keys beside it: what a key pressed goes on, what a tap pressed later does not.
            listOf(true, now, true, true),
            listOf(true, SubmitRules.PRESSED_MS, true, true),
            listOf(true, long, true, false),
            listOf(true, now, false, false),
        )) {
            assertEquals("$reader $pressedMsAgo $keyboard", field, SubmitRules.fieldKeys(keyboard as Boolean, reader as Boolean, pressedMsAgo as Long?))
        }
    }

    /** A touch lets go of a reader that the person took on; what the input focus does is undone in either case. */
    @Test
    fun aReaderSentToAStopIsHeldOnlyAgainstTheInputFocus() {
        for ((byKey, place, held) in listOf(
            Triple(false, ReaderPlace.STOP, null), Triple(true, ReaderPlace.STOP, null),
            Triple(false, ReaderPlace.TOP, true), Triple(true, ReaderPlace.TOP, true),
            Triple(false, ReaderPlace.ELSEWHERE, false), Triple(true, ReaderPlace.ELSEWHERE, true),
            Triple(false, ReaderPlace.NOWHERE, null), Triple(true, ReaderPlace.NOWHERE, true),
        )) assertEquals("$byKey $place", held, SpokenRules.readerHeld(byKey, place))
        for ((msAgo, key) in listOf(null to false, 0L to true, SubmitRules.PRESSED_MS to true, SubmitRules.PRESSED_MS + 1 to false, -1L to false)) {
            assertEquals("$msAgo", key, SubmitRules.pressedByKey(msAgo))
        }
    }

    @Test
    fun aReaderIsPutBackOnceItIsSeenElsewhere() {
        for (kept in listOf(false, true)) {
            assertEquals(!kept, SpokenRules.readerBack(seen = true, kept = kept, asked = false, touched = false))
            // Sent on meanwhile, or moved by the person: also before it is seen.
            for (seen in listOf(false, true)) for ((asked, touched) in listOf(true to false, false to true, true to true)) {
                assertEquals(false, SpokenRules.readerBack(seen, kept, asked, touched))
            }
        }
        assertNull(SpokenRules.readerBack(seen = false, kept = false, asked = false, touched = false))
    }

    @Test
    fun aFieldsErrorHasOneVoice() {
        assertNull(SpokenRules.fieldError(null, answer = true, sameVoice = false))
        // Found while the person types: the field says it, where the phone's voice speaks the app's language.
        assertEquals("Too long", SpokenRules.fieldError("Too long", answer = false, sameVoice = true))
        assertEquals("", SpokenRules.fieldError("Too long", answer = false, sameVoice = false))
        // A refusal is read on its line in either case.
        for (same in listOf(true, false)) assertEquals("", SpokenRules.fieldError("Wrong password", answer = true, sameVoice = same))
    }

    @Test
    fun aTapThatStopsWhatIsLoadingIsKnown() {
        val running = DownloadState.Running(1, 2)
        assertTrue(TapRules.stops(running, null))
        for (phase in listOf(AudioPhase.Downloading, AudioPhase.Preparing)) assertTrue(TapRules.stops(DownloadState.Idle, phase))
        for (phase in listOf(null, AudioPhase.Playing, AudioPhase.Paused)) assertFalse(TapRules.stops(DownloadState.Idle, phase))
    }

    @Test
    fun aShownBlockIsSaidWithWhatItHid() {
        val runs = listOf(RichRun("it is "), RichRun("Bob", spoiler = true), RichRun(" at ", spoiler = true), RichRun("", timestampMs = 5, spoiler = true))
        assertEquals("it is Bob at T5", RichRules.spokenShown(runs) { "T$it" })
        assertEquals("it is  Spoiler", RichRules.spokenHidden(runs, "Spoiler") { "T$it" })
    }

    @Test
    fun aRowsKeysOpenItsMenu() {
        // Enter: only while the row itself has the focus, and only when it went down here.
        val keys = MenuKeys()
        assertTrue(keys.down(MenuKey.OPEN, own = true))
        assertTrue(keys.up(MenuKey.OPEN, own = true))
        assertFalse(keys.up(MenuKey.OPEN, own = true))
        assertFalse(keys.down(MenuKey.OPEN, own = false))
        assertFalse(keys.up(MenuKey.OPEN, own = false))
        // Down on a link, which gave the focus to the row meanwhile.
        assertFalse(keys.down(MenuKey.OPEN, own = false))
        assertFalse(keys.up(MenuKey.OPEN, own = true))
        // The menu key also from a link inside.
        for (own in listOf(true, false)) {
            assertTrue(keys.down(MenuKey.MENU, own))
            assertTrue(keys.up(MenuKey.MENU, own))
        }
        // The focus left in between, or another key went up.
        assertTrue(keys.down(MenuKey.MENU, own = true))
        keys.left()
        assertFalse(keys.up(MenuKey.MENU, own = true))
        assertTrue(keys.down(MenuKey.MENU, own = true))
        assertFalse(keys.up(MenuKey.OPEN, own = true))
    }

    @Test
    fun aLargerFontGetsMoreRoomAndTheUsualOneMovesNothing() {
        for (scale in listOf(0.85f, 1f)) {
            assertFalse(LargeFont.wraps(scale))
            assertEquals(1, LargeFont.lines(scale))
        }
        for (scale in listOf(1.15f, 1.3f, 2f)) {
            assertTrue(LargeFont.wraps(scale))
            assertEquals(2, LargeFont.lines(scale))
        }
    }

    @Test
    fun aTallSheetOpensWholeForAReaderOrTheKeyboard() {
        assertFalse(SheetRules.whole(touchExploration = false, keyboard = false))
        assertTrue(SheetRules.whole(touchExploration = true, keyboard = false))
        assertTrue(SheetRules.whole(touchExploration = false, keyboard = true))
    }

    @Test
    fun aSheetKeepsFreeOnlyWhatLiesOverIt() {
        // A turned phone, three buttons: the sheet is clear of them.
        assertEquals(0, SheetRules.side(covered = 126, window = 2400, sheet = 1680))
        // A small one: the sheet is as wide as the window, or nearly so.
        assertEquals(144, SheetRules.side(covered = 144, window = 1920, sheet = 1920))
        assertEquals(44, SheetRules.side(covered = 144, window = 1920, sheet = 1720))
        assertEquals(0, SheetRules.side(covered = 0, window = 1080, sheet = 1080))
        assertEquals(10, SheetRules.side(covered = 10, window = 0, sheet = 1080))
    }

    /**
     * A sheet's height is the same wherever it stands, and at rest it stands as Material's: at its own height
     * while that ends below the status bar, else at the window's. Material alone grew it near the top.
     */
    @Test
    fun aSheetsHeightDoesNotDependOnItsPlace() {
        val window = 2400
        val bar = 128
        for (content in listOf(300, 1200, 2271, 2272, 2273, 2317, 2355, 2399, 2400, 5000)) {
            val heights = (0..window).filter { it >= bar || content > window - bar }.map { offset ->
                val kept = SheetRules.kept(offset, bar)
                val inner = content.coerceAtMost(window - kept)
                kept + if (SheetRules.fills(window - kept - inner, kept, bar)) window - kept else inner
            }
            assertEquals("$content", setOf(if (content <= window - bar) content else window), heights.toSet())
        }
        assertEquals(bar, SheetRules.kept(-40, bar))
        assertFalse("no bar to keep clear of", SheetRules.fills(free = 0, kept = 0, bar = 0))
    }

    @Test
    fun tabLeavesAFieldAndTypesNothing() {
        fun tab(down: Boolean, shift: Boolean = false, ctrl: Boolean = false, alt: Boolean = false, meta: Boolean = false) =
            FocusKeys.tab(down, shift, ctrl, alt, meta)
        assertEquals(TabMove.NEXT, tab(down = true))
        assertEquals(TabMove.PREVIOUS, tab(down = true, shift = true))
        // The way up is taken too and moves nothing again.
        assertEquals(TabMove.NOTHING, tab(down = false))
        assertEquals(TabMove.NOTHING, tab(down = false, shift = true))
        // With another modifier key it is not ours.
        for (down in listOf(true, false)) {
            assertNull(tab(down, ctrl = true))
            assertNull(tab(down, alt = true))
            assertNull(tab(down, meta = true))
            assertNull(tab(down, shift = true, ctrl = true))
        }
    }

    @Test
    fun theKeysScrollAndLetTheFocusGoAtTheEnds() {
        fun step(key: ScrollKey, back: Boolean, forward: Boolean) = FocusKeys.scroll(key, line = 20f, view = 300f, back = back, forward = forward)
        assertEquals(-20f, step(ScrollKey.UP, back = true, forward = true))
        assertEquals(20f, step(ScrollKey.DOWN, back = true, forward = true))
        assertEquals(-300f, step(ScrollKey.PAGE_UP, back = true, forward = true))
        assertEquals(300f, step(ScrollKey.PAGE_DOWN, back = true, forward = true))
        for (key in listOf(ScrollKey.UP, ScrollKey.PAGE_UP)) assertNull(step(key, back = false, forward = true))
        for (key in listOf(ScrollKey.DOWN, ScrollKey.PAGE_DOWN)) assertNull(step(key, back = true, forward = false))
        for (key in ScrollKey.entries) assertNull(step(key, back = false, forward = false))
        // Sideways: a line's height each.
        assertEquals(-20f, step(ScrollKey.LEFT, back = true, forward = false))
        assertEquals(20f, step(ScrollKey.RIGHT, back = false, forward = true))
        assertNull(step(ScrollKey.LEFT, back = false, forward = true))
        assertNull(step(ScrollKey.RIGHT, back = true, forward = false))
    }

    @Test
    fun aBusyButtonStaysEnabledAndTakesNoTap() {
        // A disabled button loses the keyboard's focus.
        for (enabled in listOf(true, false)) {
            assertTrue(SubmitRules.enabled(busy = true, enabled = enabled))
            assertFalse(SubmitRules.takesTap(busy = true, enabled = enabled))
        }
        assertTrue(SubmitRules.enabled(busy = false, enabled = true))
        assertTrue(SubmitRules.takesTap(busy = false, enabled = true))
        assertFalse(SubmitRules.enabled(busy = false, enabled = false))
        assertFalse(SubmitRules.takesTap(busy = false, enabled = false))
    }

    private fun contrast(a: Color, b: Color): Float {
        val (dark, light) = listOf(a.luminance(), b.luminance()).sorted()
        return (light + 0.05f) / (dark + 0.05f)
    }

    @Test
    fun theUnreadBarIsQuietAndReadable() {
        for ((name, c) in mapOf("light" to LightColors, "dark" to DarkColors)) {
            val ground = c.surfaceContainer
            assertTrue("$name words", contrast(c.onSurfaceVariant, ground) >= 4.5f)
            assertTrue("$name arrow", contrast(c.primary, ground) >= 3f)
            // Told from the room's ground, and not by much.
            assertTrue("$name ground ${contrast(ground, c.surface)}", contrast(ground, c.surface) in 1.03f..1.3f)
        }
    }

    @Test
    fun theBrandBlueReadsAsTextOnEveryLightSurface() {
        val c = lightColorScheme(primary = Brand)
        val surfaces = mapOf(
            "surface" to c.surface,
            "surfaceContainerLow" to c.surfaceContainerLow,
            "surfaceContainer" to c.surfaceContainer,
            "surfaceContainerHigh" to c.surfaceContainerHigh,
            "surfaceContainerHighest" to c.surfaceContainerHighest,
            "secondaryContainer" to c.secondaryContainer,
            "the button's text" to c.onPrimary,
        )
        for ((name, on) in surfaces) assertTrue("$name: ${contrast(Brand, on)}", contrast(Brand, on) >= 4.8f)
    }

    private val nothing = text("room_panel.no_results")

    @Test
    fun aSearchSaysHowItEnded() {
        fun outcome(total: Long?, shown: Int, more: Boolean, messages: Boolean = false) = SpokenRules.outcome(total, shown, more, nothing, messages)
        fun found(n: Long) = text("mobile.find.found", "count" to n)
        assertEquals(nothing, outcome(null, 0, more = false))
        assertEquals(nothing, outcome(0, 0, more = false))
        // The server counted them, or the first page is all.
        assertEquals(found(128), outcome(128, 50, more = true))
        assertEquals(found(3), outcome(null, 3, more = false))
        assertEquals(text("mobile.search_all.found", "count" to 1L), outcome(null, 1, more = false, messages = true))
        val first = text("mobile.find.first", "count" to 25L)
        assertEquals(first, outcome(null, 25, more = true))
        assertEquals(first, outcome(null, 25, more = true, messages = true))
        // A page whose rows were all left out: the next one tells.
        assertNull(outcome(null, 0, more = true))
        for (t in listOf(found(1), found(2), found(5), first)) assertResolvable(t)
    }

    @Test
    fun aSearchHasNoOutcomeWhileItRunsOrWhenItFailed() {
        val s = PagedState(text = "a", asked = "a", hits = listOf("x"), loaded = true)
        assertEquals(text("mobile.find.found", "count" to 1L), SpokenRules.outcome(s, nothing))
        assertNull(SpokenRules.outcome(s.copy(loaded = false), nothing))
        assertNull(SpokenRules.outcome(s.copy(loading = true), nothing))
        assertNull(SpokenRules.outcome(s.copy(error = SearchFailure(text("errors.network"), retry = true)), nothing))
        assertEquals(text("mobile.find.found", "count" to 9L), SpokenRules.outcome(s.copy(total = 9uL, nextOffset = 1u), nothing))
    }

    @Test
    fun anOutcomeIsSaidOnceForWhatThePersonChanged() {
        val watch = OutcomeWatch("", 1)
        // What the screen opened with, its further pages, the same list asked again.
        assertFalse(watch.next("", 1, known = false))
        assertFalse(watch.next("", 1, known = true))
        assertFalse(watch.next("", 2, known = true))
        // Typed: the old rows may show a moment longer under the new text; then the search runs, then its page is there.
        assertFalse(watch.next("a", 2, known = true))
        assertFalse(watch.next("a", 3, known = false))
        assertTrue(watch.next("a", 3, known = true))
        // Its further pages, and a pull.
        assertFalse(watch.next("a", 3, known = false))
        assertFalse(watch.next("a", 3, known = true))
        assertFalse(watch.next("a", 4, known = true))
        // Another text and back before it answered; both changes seen at once with their query.
        assertFalse(watch.next("ab", 5, known = false))
        assertFalse(watch.next("a", 6, known = false))
        assertTrue(watch.next("a", 6, known = true))
        assertTrue(watch.next("b", 7, known = true))
        // Cleared: the whole list again.
        assertTrue(watch.next("", 8, known = true))
    }

    @Test
    fun anInvitesOutcomeIsOneSentence() {
        val ann = Chosen("ann", "Ann")
        val bob = Chosen("bob", "Bob")
        val no = text("mobile.invite.refused")
        assertEquals(text("room_panel.users_added"), InviteRules.summary(InviteReport(added = listOf(ann, bob))))
        assertEquals(text("mobile.invite.partly", "added" to 1, "total" to 2), InviteRules.summary(InviteReport(added = listOf(ann), failed = listOf(bob to no))))
        assertEquals(text("mobile.invite.partly", "added" to 0, "total" to 2), InviteRules.summary(InviteReport(stopped = no, notTried = listOf(ann, bob))))
        assertEquals(text("mobile.invite.partly_unsure", "added" to 1, "total" to 2), InviteRules.summary(InviteReport(added = listOf(ann), unsure = bob)))
    }

    @Test
    fun anActionAndItsOppositeAreOneRow() {
        fun same(a: RoomAction, b: RoomAction) = assertEquals(DetailsRules.rowKey(a), DetailsRules.rowKey(b))
        same(RoomAction.FAVORITE, RoomAction.UNFAVORITE)
        same(RoomAction.ARCHIVE, RoomAction.UNARCHIVE)
        same(RoomAction.ENABLE_ENCRYPTION, RoomAction.DISABLE_ENCRYPTION)
        // Every other action has a row of its own.
        assertEquals(RoomAction.entries.size - 3, RoomAction.entries.map(DetailsRules::rowKey).toSet().size)
    }

    @Test
    fun aRoomsActionSaysOfWhichRoomItIs() {
        assertEquals("Show all 12, General", SpokenRules.ofRoom("Show all 12", "General"))
        assertEquals("Show all 12", SpokenRules.ofRoom("Show all 12", " "))
    }

    @Test
    fun enterSendsOnlyWithCtrlAlone() {
        for (bits in 0 until 16) {
            fun on(bit: Int) = bits and (1 shl bit) != 0
            assertEquals("$bits", bits == 1, FocusKeys.sends(ctrl = on(0), shift = on(1), alt = on(2), meta = on(3)))
        }
    }

    @Test
    fun aLineThatEndsInsideAWordIsFound() {
        val title = "Удалить неотправленные файлы?"
        assertFalse(LargeFont.breaksWord(title, emptyList()))
        assertFalse(LargeFont.breaksWord(title, listOf("Удалить ".length, "Удалить неотправленные ".length)))
        assertTrue(LargeFont.breaksWord(title, listOf("Удалить ".length, "Удалить неотправл".length)))
        assertTrue(LargeFont.breaksWord("Delete unsent files?", listOf("Delete uns".length)))
        // Chinese has a boundary at each character.
        assertFalse(LargeFont.breaksWord("要删除未发送的文件吗？", listOf(3, 6)))
    }

    @Test
    fun theRoomsBarAndTheUploadsGiveALargeFontRoom() {
        assertEquals(listOf(1, 1, 1, 2, 2), listOf(1f, 1.15f, 1.3f, 1.5f, 2f).map(LargeFont::titleLines))
        val low = QuoteBars.LOW_WINDOW_DP
        assertTrue(LargeFont.uploadButtonsUnder(1.3f, low))
        assertFalse(LargeFont.uploadButtonsUnder(1.15f, low))
        assertFalse(LargeFont.uploadButtonsUnder(2f, low - 1))
        // An encrypted room's button stands under the text where both have no room beside each other, never in a low window.
        assertEquals(listOf(false, false, true, true), listOf(1f, 1.15f, 1.3f, 2f).map { LargeFont.keyActionUnder(it, 411f, low) })
        assertFalse("a tablet", LargeFont.keyActionUnder(2f, 800f, low))
        assertFalse(LargeFont.keyActionUnder(2f, 411f, low - 1))
        assertEquals(listOf(3, 6, 2, 1), listOf(LargeFont.keyLines(1f, low), LargeFont.keyLines(2f, low), LargeFont.keyLines(1.3f, low - 1), LargeFont.keyLines(2f, low - 1)))
        assertEquals(listOf(1, 2, 1), listOf(LargeFont.keyTitleLines(1f, low), LargeFont.keyTitleLines(2f, low), LargeFont.keyTitleLines(2f, low - 1)))
        // Retry of the encryption banner stands under its words only where they would have too little width.
        assertEquals(listOf(false, false, true, true), listOf(1f, 1.3f, 1.5f, 2f).map { LargeFont.retryUnder(it, 360f) })
        assertEquals(listOf(false, true), listOf(1.5f, 2f).map { LargeFont.retryUnder(it, 411f) })
        assertFalse("a tablet", LargeFont.retryUnder(2f, 800f))
        // A dialog's title scrolls with its text only where the text has no room under it.
        assertTrue(LargeFont.titleScrolls(1.3f, low - 1))
        assertFalse(LargeFont.titleScrolls(1.15f, low - 1))
        assertFalse(LargeFont.titleScrolls(2f, low))
        // The sheet's buttons stay on screen but where the keyboard leaves no height.
        assertTrue(SheetRules.buttonsScroll(low - 1, keyboard = true))
        assertFalse(SheetRules.buttonsScroll(low, keyboard = true))
        assertFalse(SheetRules.buttonsScroll(low - 1, keyboard = false))
    }

    @Test
    fun theJumpButtonAndAFailedFileSayWhatTheyAreAbout() {
        assertEquals("Jump to latest", SpokenRules.jump("Jump to latest", null))
        assertEquals("Jump to latest, New messages: 5", SpokenRules.jump("Jump to latest", "New messages: 5"))
        assertEquals("a.pdf: Too large", SpokenRules.about("a.pdf", "Too large"))
    }

    private fun bobs(vararg ids: String) = ids.map { message(it, 1) }.toTypedArray()

    @Test
    fun arrivalsAreCountedAfterTheFirstTimeline() {
        val a = ArrivalsSaid()
        // Saved rows and what comes before the first page set nothing.
        a.seen(timeline(*bobs("a"), saved = true, loaded = false))
        a.seen(timeline(*bobs("a", "b"), loading = true))
        a.seen(timeline(*bobs("a", "b", "c")))
        assertNull(a.waitMs(0))
        // The user's own, and one still on its way, are no arrivals.
        a.seen(timeline(*bobs("a", "b", "c"), message("mine", 2, me = true), message("p", 3, delivery = Delivery.Sending)))
        assertNull(a.waitMs(0))
        a.seen(timeline(*bobs("a", "b", "c"), message("mine", 2, me = true), message("p", 3, delivery = Delivery.Sending), message("d", 4)))
        assertEquals(0L, a.waitMs(0))
        assertEquals(1, a.take(0))
        assertNull(a.waitMs(0))
        // The row on its way went out behind it: nothing new.
        a.seen(timeline(*bobs("a", "b", "c"), message("mine", 2, me = true), message("d", 4), message("p", 5, me = true)))
        assertNull(a.waitMs(10_000))
    }

    @Test
    fun aBurstIsSaidTogetherAtMostEveryFiveSeconds() {
        val a = ArrivalsSaid()
        a.seen(timeline(*bobs("a")))
        a.seen(timeline(*bobs("a", "b")))
        assertEquals(1, a.take(1_000))
        a.seen(timeline(*bobs("a", "b", "c")))
        a.seen(timeline(*bobs("a", "b", "c", "d", "e")))
        // What is due outlives a rotation: this object does ([ListMemory]).
        assertEquals(4_000L, a.waitMs(2_000))
        assertEquals(0L, a.waitMs(6_000))
        // A clock set back never makes it wait longer.
        assertEquals(5_000L, a.waitMs(-100_000))
        assertEquals(3, a.take(6_000))
        assertNull(a.waitMs(6_000))
        val memory = ListMemory(1u)
        assertTrue(memory.arrivals === memory.arrivals)
    }

    @Test
    fun olderPagesAndALostMarkAreNoArrivals() {
        val a = ArrivalsSaid()
        a.seen(timeline(*bobs("m"), more = true))
        a.seen(timeline(*bobs("x", "y", "m")))
        assertNull(a.waitMs(0))
        // The marked message was deleted, or the window is another one: a new mark, in silence.
        a.seen(timeline(*bobs("x", "y")))
        assertNull(a.waitMs(0))
        a.seen(timeline(*bobs("x", "y", "z")))
        assertEquals(1, a.take(0))
        // An empty room's first message is new; the first rows of one with older pages are not.
        val empty = ArrivalsSaid()
        empty.seen(timeline())
        empty.seen(timeline(*bobs("a")))
        assertEquals(1, empty.take(0))
        val hidden = ArrivalsSaid()
        hidden.seen(timeline(more = true))
        hidden.seen(timeline(*bobs("a", "b")))
        assertNull(hidden.waitMs(0))
    }

    private fun failed(id: String) = message(id, 1, me = true, delivery = Delivery.Failed(ErrorInfo(ErrorKind.NotConnected, null)))

    private fun sending(id: String) = message(id, 1, me = true, delivery = Delivery.Sending)

    private fun waiting(id: String, why: WaitReason = WaitReason.CONNECTION) = message(id, 1, me = true, delivery = Delivery.Waiting(why))

    private fun FailedSaid.at(version: Int, vararg rows: MessageRow) = next(timeline(*rows).copy(version = version.toULong())).map { it.id }

    @Test
    fun aFailedSendIsSaidOnceAlsoWhenItWasNeverSeenOnItsWay() {
        val f = FailedSaid()
        // What the room opened with is known.
        assertEquals(emptyList<String>(), f.at(1, failed("old"), sending("a")))
        assertEquals(listOf("a"), f.at(2, failed("old"), failed("a")))
        assertEquals(emptyList<String>(), f.at(3, failed("old"), failed("a")))
        // Offline: absent, then failed; two at once.
        assertEquals(listOf("b", "c"), f.at(4, failed("old"), failed("a"), failed("b"), failed("c")))
        // On its way again and failed again.
        assertEquals(emptyList<String>(), f.at(5, sending("a")))
        assertEquals(listOf("a"), f.at(6, failed("a")))
        // A timeline that loads anew drops its rows for a moment: an old failure is no new one.
        f.next(timeline(epoch = 2u))
        assertEquals(emptyList<String>(), f.next(timeline(failed("old"), failed("a"), epoch = 2u)).map { it.id })
    }

    /** However often it is tried, that a message waits is said once; that it failed for good is said then. */
    @Test
    fun aWaitingSendIsSaidOnceAndItsFailureAfterIt() {
        val f = FailedSaid()
        assertEquals(emptyList<String>(), f.at(1, waiting("old")))
        assertEquals(listOf("a"), f.at(2, waiting("old"), waiting("a")))
        assertEquals(emptyList<String>(), f.at(3, waiting("old"), sending("a")))
        assertEquals(emptyList<String>(), f.at(4, waiting("old"), waiting("a", WaitReason.NEXT_TRY)))
        assertEquals(listOf("a"), f.at(5, waiting("old"), failed("a")))
        assertEquals(emptyList<String>(), f.at(6, waiting("old"), failed("a")))
    }

    /** The row's words in the order they are read: name, mark, time. */
    @Test
    fun theListReadsWhatWasNotSentWhereTheDraftStands() {
        for ((unsent, word) in listOf(UnsentMark.FAILED to "mobile.room_mark.not_sent", UnsentMark.WAITING to "mobile.uploads.waiting")) {
            val look = RowRules.look(row("r", muted = true, draft = true, encrypted = true).copy(unsent = unsent))
            val keys = look.marks.map { RowRules.markText(it).also(::assertResolvable).key }
            assertEquals(listOf("mobile.room_mark.muted", word, "room_panel.encrypted"), keys)
        }
    }

    @Test
    fun aRetryThatFailsAtOnceIsSaidAgainAndOnce() {
        fun t(version: Int, vararg rows: MessageRow) = timeline(*rows).copy(version = version.toULong())
        val f = FailedSaid()
        f.at(1)
        assertEquals(listOf("a"), f.at(2, failed("a")))
        // The timelines between are skipped: the retry's answer says from which one on a failure is new.
        f.retried("a", t(4, failed("a")), t(5, sending("a")))
        assertEquals("the old failure still on screen", emptyList<String>(), f.at(4, failed("a")))
        assertEquals(listOf("a"), f.at(6, failed("a")))
        assertEquals(emptyList<String>(), f.at(7, failed("a")))
        assertTrue(f.retries.value.isEmpty())
        // Said already when the answer comes: not twice.
        f.at(8, sending("a"))
        assertEquals(listOf("a"), f.at(9, failed("a")))
        f.retried("a", t(7, failed("a")), t(9, failed("a")))
        assertEquals(emptyList<String>(), f.at(9, failed("a")))
        // A retry that went out, and a timeline that was replaced, say nothing.
        f.retried("a", t(9, failed("a")), t(10, sending("a")))
        assertEquals(emptyList<String>(), f.at(11, message("a", 1, me = true)))
        f.at(12, failed("b"))
        f.retried("b", t(12, failed("b")), t(13, sending("b")))
        assertEquals(emptyList<String>(), f.next(timeline(failed("b"), epoch = 2u)).map { it.id })
        assertTrue(f.retries.value.isEmpty())
    }

    @Test
    fun aFailedSendSaysWhyAndSeveralTheirNumber() {
        val resolve = { t: LocalizedText ->
            assertResolvable(t)
            t.key + t.args.joinToString("") { a -> "/" + (a.value as io.github.sokolcloud.rustket.ffi.TextValue.Text).value }
        }
        val why = SendText.failure(ErrorInfo(ErrorKind.NotConnected, null), SendAvailability.Allowed).key
        assertEquals("room_timeline.not_sent: $why", SpokenRules.notSent(listOf(failed("a")), SendAvailability.Allowed, resolve))
        // As after a restart: no reason is known, and it is not said twice.
        val back = failed("r").copy(delivery = Delivery.Failed(ErrorInfo(ErrorKind.Refused(Refusal.NOT_SENT), null)))
        assertEquals("room_timeline.not_sent", SpokenRules.notSent(listOf(back), SendAvailability.Allowed, resolve))
        assertEquals("mobile.room.not_sent_count/2", SpokenRules.notSent(listOf(failed("a"), failed("b")), null, resolve))
        // One that the server may have is never said to be not sent, alone or among others.
        val maybe = failed("m").copy(maybeSent = true)
        assertEquals("mobile.room.maybe_sent: mobile.room.maybe_sent_why", SpokenRules.notSent(listOf(maybe), SendAvailability.Allowed, resolve))
        assertEquals(
            "mobile.room.not_sent_count/2, mobile.room.maybe_sent_count/1",
            SpokenRules.notSent(listOf(failed("a"), maybe, failed("b")), null, resolve),
        )
        assertEquals(
            "mobile.room.waiting: mobile.room.waiting_why",
            SpokenRules.notSent(listOf(waiting("w")), SendAvailability.Allowed, resolve),
        )
        assertEquals(
            "mobile.room.not_sent_count/1, mobile.room.waiting_count/2",
            SpokenRules.notSent(listOf(waiting("w"), failed("a"), waiting("x")), null, resolve),
        )
        assertEquals("mobile.room.maybe_sent_count/2", SpokenRules.notSent(listOf(maybe, maybe), null, resolve))
    }

    private val spoken = { t: LocalizedText ->
        assertResolvable(t)
        t.key + t.args.joinToString("") { a -> (a.value as? TextValue.Text)?.let { "/" + it.value }.orEmpty() }
    }

    private val names = PaneNames("Work", "Site", "general", text("room_panel.thread"))

    private fun title(screen: Screen, names: PaneNames = this.names, placeholder: Boolean = false) =
        SpokenRules.paneTitle(screen, names, placeholder, spoken)

    private val media = OpenMedia(OpenRoom("S", "R"), null, MediaKind.PICTURE, "/file-upload/1/a.png", "a.png")
    private val selected = Screen.SelectText(OpenText(OpenRoom("S", "R"), null, "m", 1, "Bob", "hello", false, emptyMap()))
    private val screens = listOf(
        Screen.Starting to "mobile.app.starting",
        Screen.StartFailed(text("errors.network")) to "errors.network",
        Screen.AddServer(ScreenRules.FIRST_SERVER, cancellable = true) to "add_server.title",
        Screen.Restoring("S") to "mobile.account.restoring",
        Screen.WaitingForSecrets("S") to "mobile.account.waiting_secrets",
        Screen.Login("S") to "login.title/Site",
        Screen.Home("S") to "room_composer.ac.rooms, Work",
        Screen.Room("S", "R") to "general",
        // The room it opens: not the same title.
        Screen.Opening("S", OpenTarget("S", AppTarget.Room("R"), "general", 1)) to "mobile.find.opening, general",
        Screen.Directory("S") to "directory.title",
        Screen.SearchAll("S") to "search.hint_title",
        Screen.ThreadList("S", "R") to "room_header.threads, general",
        Screen.Search("S", "R") to "room_header.search, general",
        Screen.Thread("S", "R", "T") to "room_panel.thread",
        Screen.Account("S") to "account.title, Work",
        Screen.AppSettings("S") to "settings.title",
        Screen.Profile("S") to "account.profile",
        Screen.Notices("S") to "legal.third_party",
        Screen.Viewer(media) to "a.png",
        Screen.Video(media.copy(kind = MediaKind.VIDEO, name = "b.mp4")) to "b.mp4",
        // Not a direct message's own title, which is the author's name too.
        selected to "mobile.room.select_text_title, Bob",
        Screen.Pick(OpenPick.forward(OpenRoom("S", "R"), null, QuoteDraft("m", "Bob", "hello"))) to "quick_switcher.forward_title",
        Screen.Failed("S", ErrorInfo(ErrorKind.Internal, "x")) to "mobile.account.failed",
        Screen.Terms to "legal.terms_title",
        Screen.AgeClosed(AgeReason.ADULTS) to "mobile.age.adults_title",
        Screen.AgeClosed(AgeReason.CONFIRM) to "mobile.age.confirm_title",
    ) + NewKind.entries.map { Screen.New("S", it) to NewRules.title(it).key } +
        PanelKind.entries.map { Screen.Panel("S", "R", it) to DetailsRules.listTitle(it)!!.key }

    @Test
    fun everyScreenHasATitleOfItsOwn() {
        for ((screen, expected) in screens) assertEquals("$screen", expected, title(screen))
        assertEquals("mobile.panes.choose_room", title(Screen.Home("S"), placeholder = true))
        // Two panes with a room beside the list: the room's.
        assertEquals("general", title(Screen.Room("S", "R"), placeholder = true))
        // The debug builds' own screen has its own window.
        assertNull(title(Screen.Diagnostics))
        // The same title twice in a row would be silent.
        val all = screens.map { it.second } + "mobile.panes.choose_room"
        assertEquals(all.size, all.toSet().size)
    }

    @Test
    fun aNameNotKnownYetIsNoTitle() {
        for (blank in listOf(PaneNames(), PaneNames(" ", "", " "))) {
            for (screen in listOf(Screen.Login("S"), Screen.Home("S"), Screen.Room("S", "R"), Screen.ThreadList("S", "R"), Screen.Search("S", "R"), Screen.Account("S"))) {
                assertNull("$screen", title(screen, blank))
            }
        }
        assertNull(title(Screen.Thread("S", "R", "T"), PaneNames()))
        // A file without a name says what it is.
        assertEquals("preview.image", title(Screen.Viewer(media.copy(name = null))))
        assertEquals("preview.video", title(Screen.Video(media.copy(kind = MediaKind.VIDEO, name = " "))))
    }

    private fun account(connection: Connection, phase: AccountPhase = AccountPhase.SignedIn) = AccountSnapshot(
        1u, "s1", phase, connection, SyncStatus.Idle, Me("u1", null, null, PresenceStatus.ONLINE, null), null,
        Abilities(false, false, false, false, false), null, Encryption.Off, push = PushState(PushStatus.NO_TOKEN, null),
    )

    private val timeout = ErrorInfo(ErrorKind.Timeout, null)
    private val lost = account(Connection.Reconnecting(1u, 1_000u, timeout))
    private val trying = account(Connection.Reconnecting(1u, null, timeout))
    private val connecting = account(Connection.Connecting)
    private val online = account(Connection.Online)
    private val failed = account(Connection.Failed(timeout))
    private val suspended = account(Connection.Offline, AccountPhase.Suspended)

    @Test
    fun theConnectionIsOneOfFiveKinds() {
        val table = listOf(
            online to (ConnectionKind.ONLINE to "mobile.connection.online"),
            connecting to (ConnectionKind.CONNECTING to "connection.connecting"),
            account(Connection.Offline) to (ConnectionKind.LOST to "mobile.connection.lost"),
            lost to (ConnectionKind.LOST to "mobile.connection.lost"),
            // Neither the attempt nor the reason nor the seconds, nor that a try runs.
            trying to (ConnectionKind.LOST to "mobile.connection.lost"),
            account(Connection.Reconnecting(7u, 9_000u, timeout)) to (ConnectionKind.LOST to "mobile.connection.lost"),
            failed to (ConnectionKind.FAILED to "connection.failed"),
            suspended to (ConnectionKind.QUIET to null),
            account(Connection.Connecting, AccountPhase.Restoring) to (ConnectionKind.QUIET to null),
            account(Connection.Offline, AccountPhase.SignedOut(null)) to (ConnectionKind.QUIET to null),
        )
        for ((snapshot, expected) in table) {
            assertEquals(expected, SpokenRules.connectionKind(snapshot) to SpokenRules.connectionText(snapshot)?.also(::assertResolvable)?.key)
        }
    }

    /** The states as they come, each with how long it lasts. What is said and when, as [ConnectionSay] does it: an equal key's wait goes on. */
    private fun ConnectionSaid.saysAt(vararg states: Pair<AccountSnapshot, Long>): List<Pair<Long, String?>> {
        val out = mutableListOf<Pair<Long, String?>>()
        var waits: ConnectionSaid.Key? = null
        var (now, since) = 0L to 0L
        var judged = false
        for ((state, lasts) in states) {
            val key = key(state)
            assertEquals(key, key(state))
            if (key != waits) {
                waits = key
                since = now
                judged = false
            }
            now += lasts
            val due = since + (key.waitMs ?: continue)
            if (judged || now < due) continue
            judged = true
            if (next(key)) out += due to key.text?.key
        }
        return out
    }

    private fun ConnectionSaid.says(vararg states: Pair<AccountSnapshot, Long>): List<String?> = saysAt(*states).map { it.second }

    @Test
    fun theConnectionIsSaidOnceItHeld() {
        val said = ConnectionSaid()
        // A start that connects, a loss and a return within the delay, the background and back.
        assertEquals(emptyList<String>(), said.says(connecting to 500, online to 60_000, lost to 1_000, trying to 500, online to 60_000))
        assertEquals(emptyList<String>(), said.says(suspended to 60_000, connecting to 800, online to 60_000))
        // Lost, tried again and again: once; back: once.
        assertEquals(
            listOf("mobile.connection.lost", "mobile.connection.online"),
            said.says(
                lost to 3_000, trying to 5_000,
                account(Connection.Reconnecting(2u, 9_000u, timeout)) to 5_000, account(Connection.Reconnecting(2u, null, timeout)) to 5_000,
                online to 1, online to 60_000,
            ),
        )
        // The first try is still running when the loss has held.
        assertEquals(listOf("mobile.connection.lost", "mobile.connection.online"), said.says(lost to 500, trying to 5_000, online to 1))
        // What was said stands over the background.
        assertEquals(listOf("mobile.connection.lost", "mobile.connection.online"), said.says(lost to 500, trying to 3_000, suspended to 60_000, connecting to 800, online to 1))
        // A slow start.
        assertEquals(listOf("connection.connecting", "mobile.connection.online"), said.says(connecting to 5_000, online to 1))
        // Another reason is another failure; the same one is not.
        val other = account(Connection.Failed(ErrorInfo(ErrorKind.Network, null)))
        assertEquals(listOf("connection.failed", "connection.failed"), said.says(failed to 1, failed to 1, other to 1))
    }

    @Test
    fun aRetrysOutcomeIsSaidAlsoWhenTheStateNeverChanged() {
        val said = ConnectionSaid()
        assertEquals(listOf("connection.failed"), said.says(failed to 1))
        said.tapped()
        assertEquals(1, said.taps.value)
        // Not in the same breath as "Connecting…", then again.
        assertEquals(ListRules.QUIET_STRIP_MS, said.key(failed).waitMs)
        assertEquals(listOf("connection.failed"), said.says(failed to 2_000))
        assertEquals(0L, said.key(failed).waitMs)
        // "Connecting…" was said by the tap.
        said.tapped()
        assertEquals(listOf("mobile.connection.lost"), said.says(connecting to 5_000, lost to 500, trying to 3_000))
        said.tapped()
        assertEquals(0L, said.key(online).waitMs)
        assertEquals(listOf("mobile.connection.online"), said.says(connecting to 500, online to 1))
        // Tapped while lost: once more, however many tries follow.
        assertEquals(listOf("mobile.connection.lost"), said.says(lost to 500, trying to 3_000))
        said.tapped()
        assertEquals(listOf("mobile.connection.lost"), said.says(trying to 5_000, lost to 3_000, trying to 5_000))
    }

    /** "Connecting…" is what a person heard: nothing against it until that try has ended. */
    @Test
    fun afterATapNothingIsSaidWhileItsTryRuns() {
        val third = account(Connection.Reconnecting(3u, 9_000u, timeout))
        val itsTry = account(Connection.Reconnecting(3u, null, timeout))
        for (before in listOf(third, itsTry)) {
            val said = ConnectionSaid()
            assertEquals(listOf("mobile.connection.lost"), said.says(before to 1))
            said.tapped()
            // The wait begins with the failure and goes on through the tries that follow.
            val lines = said.saysAt(before to 100, itsTry to 60_000, lost to 500, trying to 700, account(Connection.Reconnecting(2u, 900u, timeout)) to 900, itsTry to 60_000)
            assertEquals(listOf(62_100L to "mobile.connection.lost"), lines)
        }
        // It got through.
        val said = ConnectionSaid()
        said.says(third to 1)
        said.tapped()
        assertEquals(listOf(30_100L to "mobile.connection.online"), said.saysAt(third to 100, itsTry to 30_000, online to 1))
    }

    /** Most losses heal in the first repeat, which has the whole wait for it. */
    @Test
    fun aLossThatHealsInTheFirstRepeatIsNotSaid() {
        for (before in listOf(connecting, online)) {
            assertEquals(emptyList<Any>(), ConnectionSaid().says(before to 900, lost to 2_000, trying to 1_900, online to 60_000))
            // Longer, or failed too: said.
            assertEquals(listOf(4_900L to "mobile.connection.lost"), ConnectionSaid().saysAt(before to 900, lost to 2_000, trying to 5_000))
            val second = account(Connection.Reconnecting(2u, 4_000u, timeout))
            assertEquals(listOf(3_000L to "mobile.connection.lost"), ConnectionSaid().saysAt(before to 900, lost to 2_000, trying to 100, second to 4_000))
        }
    }

    @Test
    fun theListKnowsTheRoomItComesBackFromOnce() {
        val room = Screen.Room("S", "R")
        val home = Screen.Home("S")
        fun after(vararg seen: Screen, twoPanes: Boolean = false) = LastRoom().apply { for (s in seen) seen(s, twoPanes) }
        val back = after(home, room, home)
        assertEquals("R", back.take("S"))
        assertNull(back.take("S"))
        // Over the room, and a room opened from such a screen.
        for (over in listOf(Screen.Thread("S", "R", "T"), Screen.ThreadList("S", "R"), Screen.Search("S", "R"), Screen.Panel("S", "R", PanelKind.FILES), Screen.Viewer(media), Screen.Video(media), selected)) {
            assertEquals("$over", "R", after(over, home).take("S"))
        }
        assertEquals("Q", after(room, Screen.Room("S", "Q"), home).take("S"))
        // Not after another screen, in another workspace, or beside the list.
        assertNull(after(room, Screen.Account("S"), home).take("S"))
        assertNull(after(room, home).take("T"))
        assertNull(after(room, home, twoPanes = true).take("S"))
    }

    @Test
    fun aRoomsRowsAreReadOldestFirst() {
        // The list's index 0 is the newest, at the bottom.
        val order = (0..3).sortedBy(TimelineRules::rowOrder)
        assertEquals(listOf(3, 2, 1, 0), order)
    }

    @Test
    fun aScreenReaderComesBackToTheMessageOfAText() {
        val last = LastMedia()
        last.seen(Screen.Room("S", "R"))
        assertNull(last.takeRow(OpenRoom("S", "R"), null))
        last.seen(selected)
        last.seen(Screen.Room("S", "R"))
        assertNull(last.takeRow(OpenRoom("S", "Q"), null))
        assertNull(last.takeRow(OpenRoom("S", "R"), OpenThread("S", "R", "T")))
        assertEquals("m", last.takeRow(OpenRoom("S", "R"), null))
        assertNull(last.takeRow(OpenRoom("S", "R"), null))
        last.seen(selected)
        last.forget()
        assertNull(last.takeRow(OpenRoom("S", "R"), null))
    }

    @Test
    fun aScreenReaderComesBackToTheCardOfAPicture() {
        val room = Screen.Room("S", "R")
        val last = LastMedia()
        last.seen(room)
        assertFalse(last.take(media.url))
        last.seen(Screen.Viewer(media))
        last.seen(room)
        // Another card asks first; then the one, once.
        assertFalse(last.take("/file-upload/2/b.png"))
        assertTrue(last.take(media.url))
        assertFalse(last.take(media.url))
        // The message it was opened from, not another that quotes it.
        last.seen(Screen.Viewer(media.copy(card = "M1")))
        assertFalse(last.take(media.url, "M2"))
        assertTrue(last.isOf(media.url))
        assertTrue(last.take(media.url, "M1"))
        assertFalse(last.isOf(media.url))
        // That one does not come: any other, asked for without its message.
        last.seen(Screen.Video(media.copy(card = "M1")))
        assertFalse(last.take("/file-upload/2/b.png"))
        assertTrue(last.take(media.url))
        // Opened from a list without messages.
        last.seen(Screen.Viewer(media))
        assertTrue(last.take(media.url, "M2"))
        // A card that scrolls in later takes nothing.
        last.seen(Screen.Video(media))
        last.forget()
        assertFalse(last.take(media.url))
    }

    /** The viewer went on to a picture whose card is not on screen. */
    @Test
    fun aScreenReaderComesBackToWhereTheViewerWasOpened() {
        val room = Screen.Room("S", "R")
        val opened = media.copy(card = "M1")
        val second = media.copy(url = "/file-upload/2/b.png", card = "M2")
        val last = LastMedia()
        last.seen(room)
        last.seen(Screen.Viewer(opened))
        last.seen(Screen.Viewer(second))
        last.seen(Screen.Viewer(media.copy(url = "/file-upload/3/c.png", card = "M3")))
        last.seen(room)
        assertFalse(last.take(opened.url, "M1"))
        assertFalse(last.began(second.url))
        assertFalse("a quote of it", last.takeFirst(opened.url, "M9"))
        assertTrue(last.takeFirst(opened.url, "M1"))
        assertFalse(last.takeFirst(opened.url, "M1"))
        // The card of the one shown last comes first.
        last.seen(Screen.Viewer(opened))
        last.seen(Screen.Viewer(second))
        last.seen(room)
        assertTrue(last.take(second.url, "M2"))
        assertFalse(last.takeFirst(opened.url, "M1"))
        // Opened anew before the last was forgotten; not gone on from.
        last.seen(Screen.Viewer(opened))
        last.seen(room)
        last.seen(Screen.Viewer(second))
        last.seen(room)
        assertFalse(last.takeFirst(opened.url, "M1"))
        assertFalse(last.takeFirst(second.url, "M2"))
        assertTrue(last.take(second.url, "M2"))
    }

    @Test
    fun aRoomsRowAndTheStripGetRoomAtALargeFont() {
        assertEquals(listOf(false, false, true, true), listOf(1f, 1.3f, 1.5f, 2f).map(LargeFont::timeBelow))
        assertEquals(listOf(2, 4, 4), listOf(1f, 1.3f, 2f).map(LargeFont::stripLines))
    }

    @Test
    fun theTimeIsTypedWhereTheClockDoesNotServe() {
        assertEquals(listOf(true, true, false, false), listOf(411, 639, 640, 914).map(PickerRules::low))
        fun typed(low: Boolean = false, keyboard: Boolean = false, scale: Float = 1f, asked: Boolean? = null) = PickerRules.timeTyped(low, keyboard, scale, asked)
        fun switch(low: Boolean = false, keyboard: Boolean = false, scale: Float = 1f) = PickerRules.timeSwitch(low, keyboard, scale)
        // Upright, by touch, at the usual font: the clock alone, as ever.
        assertFalse(typed() || switch())
        assertFalse(typed(scale = 1.15f) || switch(scale = 1.15f))
        // With a keyboard or a large font typed at first, and the user's to switch.
        for ((keyboard, scale) in listOf(true to 1f, false to 1.3f, true to 2f)) {
            assertTrue(typed(keyboard = keyboard, scale = scale) && switch(keyboard = keyboard, scale = scale))
            assertFalse(typed(keyboard = keyboard, scale = scale, asked = false))
        }
        // A low window has no room for the clock, whatever was asked for upright.
        assertTrue(typed(low = true) && typed(low = true, asked = false))
        assertFalse(switch(low = true, keyboard = true, scale = 2f))
    }

    @Test
    fun theLinkWithTheFocusIsFoundByItsStyle() {
        val colors = androidx.compose.material3.lightColorScheme()
        val plain = androidx.compose.ui.text.SpanStyle(color = colors.primary)
        val styles = listOf(
            plain,
            plain.copy(textDecoration = androidx.compose.ui.text.style.TextDecoration.Underline),
            plain.copy(textDecoration = androidx.compose.ui.text.style.TextDecoration.LineThrough),
            plain.copy(textDecoration = androidx.compose.ui.text.style.TextDecoration.Underline, background = colors.tertiaryContainer),
        ).map { io.github.sokolcloud.rustket.ui.focusedLink(it, colors) }
        fun text(focused: Int?) = androidx.compose.ui.text.buildAnnotatedString {
            append("See ")
            styles.forEachIndexed { i, s ->
                // As Compose lays a link out: its style, with the focused one over it.
                val look = if (i == focused) s.style!!.merge(s.focusedStyle) else s.style!!
                pushStyle(look)
                addLink(androidx.compose.ui.text.LinkAnnotation.Clickable("$i", s, null), length, length + 4)
                append("link")
                pop()
                append(" ")
            }
        }
        assertNull(io.github.sokolcloud.rustket.ui.focusedRange(text(null)))
        for (i in styles.indices) assertEquals((4 + 5 * i)..(7 + 5 * i), io.github.sokolcloud.rustket.ui.focusedRange(text(i)))
    }

    @Test
    fun aHiddenSpoilersTextIsNeverReadableByTheFocus() {
        for (colors in listOf(lightColorScheme(), androidx.compose.material3.darkColorScheme())) {
            for (link in listOf(null, "https://example.org/secret")) for (strike in listOf(false, true)) for (mention in listOf(null) + MentionLook.entries) {
                val run = RichRun("secret", spoiler = true, strike = strike, link = link, mention = mention)
                val s = io.github.sokolcloud.rustket.ui.focusedLink(io.github.sokolcloud.rustket.ui.runStyle(run, hidden = true, colors), colors)
                val look = s.style!!.merge(s.focusedStyle)
                assertEquals("$run", look.background, look.color)
                // It still has a look of its own, or the ring would not find it.
                assertTrue("$run", look != s.style)
            }
        }
        // Shown, a link looks as a link.
        val shown = io.github.sokolcloud.rustket.ui.runStyle(RichRun("x", spoiler = true, link = "https://example.org"), hidden = false, lightColorScheme())
        assertEquals(androidx.compose.ui.text.style.TextDecoration.Underline, shown.textDecoration)
    }

    @Test
    fun aMentionThatOpensSomethingIsUnderlinedAndReadableWithTheFocus() {
        val line = androidx.compose.ui.text.style.TextDecoration.Underline
        for (colors in listOf(lightColorScheme(), androidx.compose.material3.darkColorScheme())) for (mention in MentionLook.entries) {
            val run = RichRun("@a", mention = mention)
            assertNull(io.github.sokolcloud.rustket.ui.runStyle(run, hidden = false, colors).textDecoration)
            val style = io.github.sokolcloud.rustket.ui.runStyle(run, hidden = false, colors, taps = true)
            assertEquals(line, style.textDecoration)
            val look = style.merge(io.github.sokolcloud.rustket.ui.focusedLink(style, colors).focusedStyle)
            assertTrue("$mention", look != style)
            // A name on a ground keeps the ground its colour is made for.
            if (style.background != androidx.compose.ui.graphics.Color.Unspecified) assertEquals(style.background, look.background)
            assertNull(io.github.sokolcloud.rustket.ui.runStyle(run, hidden = true, colors, taps = true).textDecoration)
        }
    }

    @OptIn(androidx.compose.material3.ExperimentalMaterial3Api::class)
    @Test
    fun aTimeThatIsNoneStaysNoneOverARotation() {
        fun turned(time: androidx.compose.material3.TimePickerState) = with(io.github.sokolcloud.rustket.ui.PickedTime) {
            restore(androidx.compose.runtime.saveable.SaverScope { true }.save(time)!!)!!
        }
        for ((is24, hour, typed) in listOf(Triple(true, 2, 25), Triple(false, 1, 13))) {
            val time = androidx.compose.material3.TimePickerState(hour, 5, is24, androidx.compose.material3.TimePickerSelectionMode.Minute)
            assertTrue(turned(time).isInputValid)
            time.hourInput = typed
            val after = turned(time)
            assertFalse(after.isInputValid)
            assertEquals(listOf(hour, 5, is24, typed), listOf(after.hour, after.minute, after.is24hour, after.hourInput))
            assertEquals(androidx.compose.material3.TimePickerSelectionMode.Minute, after.selection)
            // A right hour typed over it is taken.
            after.hourInput = 3
            assertTrue(after.isInputValid && after.hour == 3)
        }
        val time = androidx.compose.material3.TimePickerState(9, 30, true, androidx.compose.material3.TimePickerSelectionMode.Hour)
        time.minuteInput = 75
        assertFalse(turned(time).isInputValid)
    }

    @Test
    fun aNoticeWithAnActionWaitsForWhoNeedsTime() {
        assertTrue(SheetRules.noticeStays(action = true, touchExploration = true, keyboard = false))
        assertTrue(SheetRules.noticeStays(action = true, touchExploration = false, keyboard = true))
        assertFalse(SheetRules.noticeStays(action = true, touchExploration = false, keyboard = false))
        assertFalse(SheetRules.noticeStays(action = false, touchExploration = true, keyboard = true))
    }

    @Test
    fun aListThatIsAlwaysItsTextsOwnNeedsNoQuery() {
        val watch = OutcomeWatch("", null)
        assertFalse(watch.next("", null, known = false))
        assertTrue(watch.next("a", null, known = true))
        assertFalse(watch.next("a", null, known = true))
        assertFalse(watch.next("ab", null, known = false))
        assertTrue(watch.next("ab", null, known = true))
        // Cleared, and the same text again.
        assertFalse(watch.next("", null, known = false))
        assertTrue(watch.next("ab", null, known = true))
    }

    @Test
    fun theOutcomesOfTheListsWithoutAPager() {
        fun key(t: LocalizedText?) = t?.let { assertResolvable(it); it }
        val nothing = text("sidebar.no_results")
        val room = row("a")
        val own = ListContent.Rooms(RoomListView.of(snapshot(3u, "a", section("fav", room), section("c", room, row("b"))), emptySet()))
        val answered = FindState("a", results(rooms = listOf(foundRoom("X", joined = false)), people = listOf(foundPerson("ann"))))
        fun outcome(content: ListContent, find: FindState) = key(SearchLines.outcome(SearchLines.of(content, find, "a") { false }))
        // A room in two sections is one.
        assertEquals(text("mobile.find.found", "count" to 4L), outcome(own, answered))
        assertEquals(nothing, outcome(ListContent.NothingFound, FindState("a", results())))
        assertNull(outcome(own, FindState("a", asking = true)))
        assertNull(outcome(ListContent.Searching, answered))
        assertNull(outcome(own, FindState("a", partial = true)))

        val page = DirectoryState(rows = listOf(dirRow("1"), dirRow("2")), total = 40, nextOffset = 2u, loaded = true)
        assertEquals(text("mobile.find.found", "count" to 40L), key(DirectoryRules.outcome(page)))
        assertEquals(text("mobile.find.first", "count" to 2L), key(DirectoryRules.outcome(page.copy(total = null))))
        assertEquals(text("directory.empty"), key(DirectoryRules.outcome(DirectoryState(total = 0, loaded = true))))
        assertNull(DirectoryRules.outcome(page.copy(loading = true)))
        assertNull(DirectoryRules.outcome(page.copy(error = nothing)))
        assertNull(DirectoryRules.outcome(DirectoryState()))

        val threads = ThreadListState(ThreadQuery(), ThreadQuery(), snapshot(io.github.sokolcloud.rustket.ffi.ThreadFilter.ALL, listRow("T")))
        assertEquals(text("mobile.find.found", "count" to 1L), key(ThreadListRules.outcome(threads)))
        val first = threads.list!!.copy(total = 30uL, hasMore = true)
        assertEquals(text("mobile.find.found", "count" to 30L), key(ThreadListRules.outcome(threads.copy(list = first))))
        assertEquals(text("room_panel.no_threads"), key(ThreadListRules.outcome(threads.copy(list = snapshot()))))
        assertNull(ThreadListRules.outcome(threads.copy(list = snapshot(loading = true))))
        assertNull(ThreadListRules.outcome(threads.copy(list = snapshot(error = timeout))))
        assertNull(ThreadListRules.outcome(threads.copy(paging = true)))
        assertNull(ThreadListRules.outcome(threads.copy(failed = nothing)))
        assertNull(ThreadListRules.outcome(threads.copy(list = null)))
    }

    @Test
    fun aChosenSortSaysBoth() {
        assertEquals("Chosen, ascending", SpokenRules.chosenOrder("Chosen", "ascending"))
    }

    @Test
    fun theHandlesPlaceholderIsNoHeader() {
        val real = timeline()
        val empty = real.header.copy(avatarUrl = "")
        assertNull(RoomScreenRules.header(null))
        assertNull(RoomScreenRules.header(real.copy(epoch = 0uL, version = 0uL, header = empty)))
        // A real one may have no avatar, and the first timeline may have no version yet.
        assertEquals(empty, RoomScreenRules.header(real.copy(epoch = 1uL, version = 0uL, header = empty)))
        assertEquals(empty, RoomScreenRules.header(real.copy(epoch = 0uL, version = 1uL, header = empty)))
        val withAvatar = empty.copy(avatarUrl = "/avatar/room/R")
        assertEquals(withAvatar, RoomScreenRules.header(real.copy(epoch = 0uL, version = 0uL, header = withAvatar)))
    }

    @Test
    fun aStatusThatWasSetIsSaidWithItsWord() {
        assertEquals("Status: In a meeting", SpokenRules.statusSet("Status", " In a meeting ", "Away"))
        // Cleared: what is left of the status.
        assertEquals("Status: Away", SpokenRules.statusSet("Status", "", "Away"))
        assertNull(SpokenRules.statusSet("Status", " ", null))
    }
}
