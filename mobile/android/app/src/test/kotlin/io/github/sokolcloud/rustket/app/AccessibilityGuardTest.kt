package io.github.sokolcloud.rustket.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/** Guards over the screens' sources for screen readers, large fonts and keyboards: no JVM test draws them. */
class AccessibilityGuardTest {
    private val sources: Map<String, String> by lazy {
        val p = "src/main/kotlin/io/github/sokolcloud/rustket/ui"
        val dir = listOf(java.io.File(p), java.io.File("app/$p")).first { it.isDirectory }
        dir.listFiles()!!.filter { it.extension == "kt" }.associate { it.name to SourceGuard.stripComments(it.readText()) }
    }

    private fun ui(file: String) = sources[file] ?: error("$file not found")

    /** The calls of [name] in [code], each whole: from its name to the parenthesis that closes it. */
    private fun calls(code: String, name: Regex): List<String> = name.findAll(code)
        .filterNot { code.substring(0, it.range.first).endsWith("fun ") }
        .map { m ->
            var depth = 0
            var end = m.range.last
            for (i in m.range.last until code.length) {
                if (code[i] == '(') depth++
                if (code[i] == ')') depth--
                if (depth == 0) {
                    end = i
                    break
                }
            }
            code.substring(m.range.first, end + 1)
        }
        .toList()

    private val field = Regex("""\b(Outlined|Basic)?(Secure)?TextField\(""")

    /** Every `Row` of [code] with its content, its header on one line or on several. */
    private fun rows(code: String): List<String> =
        Regex("""\n( *)Row(?:\([^\n]*|\(\n[\s\S]*?\n\1\)) \{\n[\s\S]*?\n\1\}""").findAll(code).map { it.value }.toList()

    private fun function(code: String, start: String): String {
        val at = code.indexOf(start)
        assertTrue("$start not found", at >= 0)
        return code.substring(at, code.indexOf("\n}\n", at))
    }

    @Test
    fun tabLeavesEveryFieldOfSeveralLines() {
        var several = 0
        for ((file, code) in sources) {
            for (call in calls(code, field)) {
                // A secure field is of one line; one that only shows a text takes no tab.
                if (call.contains("SecureTextField(") || call.contains("onValueChange = {},")) continue
                val one = call.contains("singleLine = true") || call.contains("TextFieldLineLimits.SingleLine")
                assertTrue("$file: $call", one || call.contains(".tabLeaves()"))
                if (!one) several++
            }
        }
        // The composer, the files' caption, the report, a new room's topic, a room's texts, the bio, a new
        // discussion's name and first message.
        assertEquals(8, several)
        val leaves = function(ui("Common.kt"), "fun Modifier.tabLeaves(")
        assertTrue(leaves.contains("onPreviewKeyEvent"))
        assertTrue(leaves.contains("TabMove.NEXT -> focus.moveFocus(FocusDirection.Next)"))
        assertTrue(leaves.contains("TabMove.PREVIOUS -> focus.moveFocus(FocusDirection.Previous)"))
    }

    @Test
    fun aFieldWithoutALabelKeepsItsNameOnceSomethingIsTyped() {
        var hinted = 0
        for ((file, code) in sources) {
            for (call in calls(code, field)) {
                // It would be read in place of the text typed. (An icon in the field may have one.)
                val at = call.lastIndexOf("modifier = ")
                if (at >= 0) assertFalse("$file: $call", call.substring(at).substringBefore("trailingIcon = ").contains("contentDescription"))
                if (call.contains(Regex("""\blabel = """))) continue
                assertTrue("$file: $call", call.contains(".fieldHint("))
                hinted++
            }
        }
        assertEquals(11, hinted)
        // The composer says that a message is being edited.
        assertTrue(ui("RoomScreen.kt").contains(".fieldHint(value.text, if (editing != null) str(R.string.room_composer_editing) else hint)"))
        assertTrue(function(ui("Common.kt"), "fun Modifier.fieldHint(").contains("semantics { hintText = said }"))
    }

    @Test
    fun announcementsGoThroughOnePlace() {
        for ((file, code) in sources) if (file != "Common.kt") assertFalse(file, code.contains("announceForAccessibility"))
        assertEquals(1, Regex("announceForAccessibility").findAll(ui("Common.kt")).count())
        // These hold secrets: their texts are live lines on screen, nothing else.
        for (file in listOf("CredentialSheet.kt", "DeleteAccountSheet.kt", "Encryption.kt")) assertFalse(file, ui(file).contains("rememberSay("))
        val line = function(ui("Common.kt"), "fun ErrorLine(")
        assertTrue(line.contains("liveRegion = LiveRegionMode.Polite"))
        assertTrue(line.contains("if (spoken != null) contentDescription = spoken"))
    }

    @Test
    fun aBusyButtonKeepsItsNode() {
        val button = function(ui("Common.kt"), "fun SubmitButton(")
        assertEquals(1, Regex("""\bButton\(""").findAll(button.substringAfter("{")).count())
        assertTrue(button.contains("onClick = { if (SubmitRules.takesTap(busy, enabled)) onClick() },"))
        assertTrue(button.contains("enabled = SubmitRules.enabled(busy, enabled),"))
        assertTrue(button.contains("if (busy) stateDescription = busyLabel"))
        assertTrue(ui("Settings.kt").contains("SubmitButton(\n                label = str(R.string.room_panel_save),"))
        // Under its own question too.
        assertTrue(ui("Settings.kt").contains("enabled = SettingsRules.offersSave(state),"))
    }

    @Test
    fun everyChosenChipShowsACheck() {
        var chips = 0
        for ((file, code) in sources) {
            for (call in calls(code, Regex("""\bFilterChip\("""))) {
                assertTrue("$file: $call", call.contains("leadingIcon = chosenCheck("))
                chips++
            }
        }
        assertEquals(6, chips)
    }

    @Test
    fun theLoadingRingHasWords() {
        val ring = function(ui("Common.kt"), "fun LoadingRing(")
        assertTrue(ring.contains("label: String = str(R.string.sidebar_thread_loading)"))
        assertTrue(ring.contains("semantics { contentDescription = label }"))
        assertFalse(ring.contains("liveRegion"))
    }

    @Test
    fun theKeyboardsFocusIsARing() {
        val theme = function(ui("Theme.kt"), "fun RustketTheme(")
        val inside = theme.substringAfter("MaterialTheme(colorScheme = colors) {", "")
        assertTrue(inside.contains("CompositionLocalProvider(LocalRippleThemeConfiguration provides RippleDefaults.InsetFocusRingThemeConfiguration, content = content)"))
    }

    @Test
    fun aTextThatScrollsTakesTheKeysAndNoTouchFocus() {
        val scroll = function(ui("Common.kt"), "fun Modifier.keyScroll(")
        assertTrue(scroll.contains("canFocus = scrolls && input.inputMode == InputMode.Keyboard"))
        assertTrue(scroll.contains("FocusKeys.scroll(key, line, viewPx().toFloat(), state.canScrollBackward, state.canScrollForward) ?: return@onKeyEvent false"))
        assertTrue(scroll.contains("state.dispatchRawDelta(by)"))
        // `focusable()` would make a screen reader read the whole text as one stop.
        assertTrue(scroll.contains(".focusTarget()"))
        assertFalse(scroll.contains(".focusable("))
    }

    @Test
    fun aMessageIsOneStopAndTheKeyboardReachesIt() {
        val line = function(ui("MessageRow.kt"), "fun MessageLine(")
        assertTrue(line.contains("val keys = if (openMenu != null) Modifier.messageKeys(rowFocus, openMenu) else Modifier"))
        // Not a collapsed row: its line is a stop of its own.
        val stop = line.substringAfter("val stop = if (collapsed == null) {", "").substringBefore("Row(")
        // Its inner stops from top to bottom (the traversal group), and the place a jump sends a screen reader to.
        assertEquals(
            "Modifier.semantics(mergeDescendants = true) { label?.let { contentDescription = it } isTraversalGroup = true }.readerStop(here).then(keys)",
            stop.substringBefore("} else {").trim().replace(Regex("""\s+"""), " "),
        )
        assertEquals("Modifier\n            }", stop.substringAfter("} else {").trim())
        assertTrue(line.contains("modifier = longPress\n                    .then(stop)"))
        assertTrue(line.contains("longPress.semantics(mergeDescendants = true) {}.readerStop(here).then(keys))"))
        val keys = function(ui("MessageRow.kt"), "private fun Modifier.messageKeys(")
        // From outside in: the keys, the focus only in the keyboard's mode, the ring.
        val order = listOf(".onKeyEvent {", ".focusRequester(focus)", ".focusProperties { canFocus = input.inputMode == InputMode.Keyboard }", ".onFocusChanged {", ".indication(source, LocalIndication.current)", ".focusable(interactionSource = source)")
            .map { keys.indexOf(it) }
        assertTrue("$order", order.first() >= 0 && order == order.sorted())
        assertTrue(keys.contains("KeyEventType.KeyUp -> keys.up(key, own).also { if (it) openMenu() }"))
        // The avatar does what the name does: no stop.
        assertTrue(line.contains(".clearAndSetSemantics {}\n                            .focusProperties { canFocus = false }\n                            .authorTap("))
    }

    @Test
    fun aHiddenSpoilerIsNowhereButInItsLabel() {
        val block = function(ui("MessageRow.kt"), "private fun BlockContent(")
        assertTrue(block.contains("RichRules.spokenHidden(block.runs, spoilerLabel, formatTime)"))
        // In this order: the other one loses the stop.
        assertTrue(block.contains("Modifier.semantics(mergeDescendants = true) {}.clearAndSetSemantics {\n            contentDescription = said\n            role = Role.Button\n            onClick {\n                opened = true\n                show(true)"))
        // Shown from here, it stays a stop: a reader whose place goes cuts off what is being said.
        assertTrue(block.contains("opened -> Modifier.semantics(mergeDescendants = true) {}"))
        assertTrue(block.contains("Box(modifier = reveal) {"))
        // Nor is it said after a jump, or when a collapsed row is shown.
        val line = function(ui("MessageRow.kt"), "fun MessageLine(")
        assertTrue(line.contains("model.attachments, spoiler.takeUnless { revealed }, hiddenWords, formats.stamp, resolver::resolve,"))
        assertTrue(line.contains("if (reached && session.takeAnnouncement(row.id) && !here.take()) say(spoken(instead))"))
        // "Jump to latest" sends a screen reader to the newest, which it reads.
        assertTrue(line.contains("if (!called) return@LaunchedEffect\n        if (!here.takeSettled()) say(spoken(instead))\n        onCalled()"))
        assertEquals(1, sources.values.sumOf { Regex("""\bshownRow\(""").findAll(it).count() })
        assertEquals(3, Regex("""\bspoken\(""").findAll(line).count())
    }

    @Test
    fun whatAMessageIsMadeOfHasWords() {
        val rows = ui("MessageRow.kt")
        assertTrue(function(rows, "fun DaySeparator(").contains("semantics { heading() }"))
        assertTrue(function(rows, "fun UnreadDivider(").contains("semantics { heading() }"))
        assertEquals(2, Regex("""heading\(\)""").findAll(rows).count())
        assertTrue(function(rows, "private fun RichBlockLine(").contains("Barred(Modifier.fillMaxWidth(), count = block.quoteDepth.coerceAtMost(RichRules.MAX_INDENT), spoken = quote) {"))
        // Its words are on a node beside the text: on one that holds it, they would be read in its place.
        val barred = function(rows, "internal fun Barred(").substringAfter("{\n").replace(Regex("""\s+"""), " ").trim()
        assertEquals(
            "Box(modifier) { if (spoken != null) Spacer(Modifier.size(BAR_WIDTH, 8.dp).semantics { contentDescription = spoken }) " +
                "Box(Modifier.bars(MaterialTheme.colorScheme.outlineVariant, count, radius)) { content() } }",
            barred,
        )
        assertEquals(3, Regex("""\bBarred\(""").findAll(ui("Attachments.kt")).count())
        assertTrue(function(rows, "private fun BlockKindContent(").contains("modifier = Modifier.clearAndSetSemantics { contentDescription = mark })"))
        assertTrue(function(rows, "private fun BlockKindContent(").contains("Box(Modifier.clearAndSetSemantics { this.text = text }.keyScroll(scroll, Orientation.Horizontal) { scroll.viewportSize }.horizontalScroll(scroll)) {"))
        // For a screen reader nothing scrolls inside a row (a table wraps): its swipes would never leave it.
        assertEquals(1, Regex("""horizontalScroll\(""").findAll(rows).count())
        val chips = function(rows, "private fun Reactions(")
        assertTrue(chips.contains("if (waiting) stateDescription = working"))
        assertEquals(1, Regex("""clearAndSetSemantics \{\}""").findAll(chips).count())
        val quote = function(ui("Attachments.kt"), "private fun QuoteView(")
        assertTrue(quote.contains("spoken = if (q.author == null && q.tsMs == null) str(R.string.room_composer_format_quote) else null"))
        assertTrue(quote.contains("Modifier.semantics { quoteOf?.let { contentDescription = it } }"))
        assertTrue(quote.contains("if (q.author == null) Modifier.semantics { contentDescription = quoteAt } else Modifier"))
        val actions = ui("MessageActions.kt")
        assertTrue(function(actions, "private fun ReactionHead(").contains(".semantics(mergeDescendants = true) {}\n            .clearAndSetSemantics {"))
        assertTrue(function(actions, "private fun ReactorLine(").contains("Modifier.semantics(mergeDescendants = true) {}"))
        assertTrue(function(actions, "private fun WhoSheet(").contains("LoadingRing("))
    }

    @Test
    fun aFilesCardSaysWhatItDoesAndThatItFailed() {
        val card = function(ui("FileCards.kt"), "internal fun FileCard(")
        assertTrue(card.contains("val tapLabel = TapRules.label(f.kind, state, tap, sound?.phase)?.let { tr(it) }"))
        // Nothing to tap: no clickable at all, for a disabled one takes the row's long press away.
        // One that failed under a screen reader stays its stop, with the row's menu.
        assertTrue(card.contains(Regex("""if \(tapLabel != null\) \{\s+\(if \([^\n]+\) Modifier\.readerBackFrom\(ref\.url\) else Modifier\)\.combinedClickable\([^{}]+\} else if \(failure != null\) \{\s+Modifier\.semantics\(mergeDescendants = true\) \{\s+if \(onLongPress != null\) \{\s+onLongClick\(""")))
        assertTrue(card.contains(Regex("""\} else \{\s+Modifier\s+\}""")))
        assertEquals(1, Regex("""combinedClickable\(""").findAll(card).count())
        assertFalse(card.contains("enabled = "))
        assertTrue(card.contains("SayFailure(core.failureVoices, ref, failure?.let { tr(it) }, actor.tries.value + plays)"))
        // The button that was pressed stays while the sound downloads.
        assertTrue(card.contains(Regex("""when \{\s+f\.kind == FileKind\.AUDIO -> PlayButton\(sound\?\.phase, state as\? DownloadState\.Running, tapLabel, failure\?\.let \{ tr\(it\) \}, onTap\)\s+state is DownloadState\.Running -> DownloadRing\(""")))
        val voice = function(ui("FileCards.kt"), "internal fun SayFailure(")
        assertTrue(voice.contains("if (watch.next(failure != null) && voices.take(ref, watch)) failure?.let(say)"))
        assertTrue(voice.contains("if (watch.tried(tries)) {\n            voices.tried(ref, watch)"))
        assertTrue(voice.contains("onDispose { voices.gone(ref, watch) }"))
        val button = function(ui("FileCards.kt"), "private fun PlayButton(")
        // Its reason is not read again with the card.
        assertTrue(card.contains(Regex("""tr\(failure\),\s+style = [^\n]+\s+color = [^\n]+\s+maxLines = 2,\s+overflow = [^\n]+\s+modifier = if \(tapLabel == null\) Modifier\.clearAndSetSemantics \{\} else Modifier,""")))
        // The slider's own semantics say where the keyboard is, as Material's would.
        val seek = function(ui("FileCards.kt"), "private fun Seek(")
        assertTrue(seek.contains("interactionSource = source,") && seek.contains(".focusRequester(focus).semantics(mergeDescendants = true) {}.clearAndSetSemantics {"))
        assertTrue(seek.contains(Regex("""if \(enabled\) \{\s+focused = hasFocus\s+requestFocus \{ focus\.requestFocus\(\) \}""")))
        // One node, which stays when the sound fails (Material's button would go with its tap): it then
        // says why, and still takes no press.
        assertTrue(button.contains(Regex("""\} else \{\s+Modifier\.semantics\(mergeDescendants = true\) \{\s+role = Role\.Button\s+disabled\(\)\s+failure\?\.let \{ stateDescription = it \}""")))
        assertFalse(button.contains("enabled = "))
        assertEquals(0, Regex("""\bIconButton\(""").findAll(button).count())
        assertEquals(1, Regex("""\.clickable\(""").findAll(button).count())
        assertEquals(1, Regex("""\bBox\(""").findAll(button).count())
        assertTrue(button.contains("if (download != null) downloadingText(download) else str("))
        assertTrue(button.contains("loading -> R.string.sidebar_thread_loading"))
        assertTrue(function(ui("FileCards.kt"), "internal fun FileMenuButton(").contains("actor.ref.name?.let { str(R.string.mobile_files_menu_of, it) }"))
        // The try is counted before the download starts.
        val actor = function(ui("Files.kt"), "fun rememberFileActor(")
        assertTrue(actor.indexOf("tries.intValue++") in 0 until actor.indexOf("downloads?.start("))
        val asFile = function(ui("Attachments.kt"), "private fun PictureAsFile(")
        assertTrue(asFile.contains("SayFailure(media.core.failureVoices, ref, failure, actor.tries.value)"))
        assertTrue(asFile.contains("clearAndSetSemantics { contentDescription = progress }"))
        val box = function(ui("Attachments.kt"), "private fun FileInBox(")
        assertTrue(box.contains("contentDescription = description.takeIf { p.name == null },"))
        assertFalse(box.contains("semantics("))
    }

    @Test
    fun whatTakesItsOwnButtonAwayIsSaid() {
        val failed = function(ui("MessageRow.kt"), "private fun Failed(")
        // "Send now" in Russian at a large font leaves no room for the second button in a line.
        assertTrue(failed.contains(Regex("""FlowRow \{\s+val again = RowTexts\.sendButton\(row\.delivery\)""")))
        assertTrue(failed.contains("session.retrySend(row.id, sealed)\n                    say(sending)\n                    toRow()"))
        assertTrue(failed.contains("val inField = toField()\n                    if (input.inputMode == InputMode.Keyboard && !inField) focus.moveFocus(FocusDirection.Next)\n                    session.discard(row.id)\n                    say(discarded)"))
        val line = function(ui("MessageRow.kt"), "fun MessageLine(")
        // "Show message": a screen reader goes on to the message that took the line's place; said only where it cannot.
        assertTrue(line.contains(Regex("""toRow\(\)\s+if \(!here\.take\(\)\) \{\s+say\(spoken\(null\)\)\s+opening\?\.show\(linesBack\)\s+\}\s+showing = false\s+opening = null""")))
        // "Show more" likewise, under the text that was cut; without a reader the place where it was cut stays.
        assertTrue(line.contains("if (showing && collapsed == null || opening != null && model.opened) {"))
        assertTrue(line.contains(Regex("""session\.showMore\(row\.id\)\s+opening = at\s""")))
        for ((place, end) in listOf("BODY" to "bodyEnd", "ATTACHMENTS" to "attachmentsEnd")) {
            assertTrue(line.contains(Regex("if \\(model\\.more == MorePlace\\.$place\\) ShowMore \\{ more\\($end\\) \\}\\s+MessageModels\\.cutNote\\(row, model, MorePlace\\.$place\\)")))
            assertTrue(line.contains("Modifier.cutPlace($end, isCut = model.more == MorePlace.$place)"))
        }
        assertTrue(line.indexOf("ShowMore { more(bodyEnd) }") in line.indexOf("Body(row, model.body")..line.indexOf("Attachments("))
        assertTrue(line.indexOf("ShowMore { more(attachmentsEnd) }") > line.indexOf("Attachments("))
        assertEquals(2, Regex("""Failed\(session, row, toRow, toField\)""").findAll(line).count())
        assertTrue(ui("RoomScreen.kt").contains("toField = composerFocus::goOn,"))
        // A spoiler, in the text and in what is attached: what it hid.
        assertTrue(line.contains(Regex("""val reveal = \{ text: String, stays: Boolean ->\s+revealed = true\s+say\(text\)\s+if \(!stays\) toRow\(\)\s+\}""")))
        assertEquals(1, Regex("""revealed = true""").findAll(line).count())
        assertTrue(line.contains("Body(row, model.body, revealed, reveal, formats"))
        assertTrue(line.contains(Regex("""formats,\s+revealed,\s+reveal,\s+openLink""")))
        assertTrue(function(ui("MessageRow.kt"), "private fun BlockContent(").contains("val show = { stays: Boolean -> onReveal(RichRules.spokenShown(block.runs, formatTime), stays) }"))
        val actions = ui("MessageActions.kt")
        assertTrue(function(actions, "fun MessageActionsLayer(").contains("SpokenRules.ownReaction(g.emoji, it.reactions)"))
        // Only one that is given, not one taken back.
        assertTrue(actions.contains("if (it.givenKey == null) onGiven("))
        assertTrue(actions.contains("if (!given) onGiven("))
    }

    @Test
    fun theMessagesSheetsAreNamedReadToTheEndAndReachedByTab() {
        val actions = ui("MessageActions.kt")
        assertTrue(function(actions, "private fun MenuSheet(").contains("modifier = Modifier.sheetTitle(title), "))
        // The only two that can open half: whole for a screen reader and the keyboard.
        for (sheet in listOf("private fun PickerSheet(", "private fun MenuSheet(")) {
            assertTrue(sheet, function(actions, sheet).contains("rememberSheetState(skipPartiallyExpanded = rememberWholeSheet())"))
        }
        for ((file, code) in sources) assertFalse(file, code.contains("rememberSheetState()"))
        // The delete question and the one before leaving an edit scroll.
        assertEquals(2, Regex("""\bAlertDialog\(""").findAll(actions).count())
        assertEquals(2, Regex("""\bDialogText \{""").findAll(actions).count())
        // A change of the input under an open sheet does not make a new one.
        assertTrue(function(ui("Common.kt"), "fun rememberWholeSheet(").contains("return remember {"))
    }

    @Test
    fun noTextIsInTheOutlinesColour() {
        for ((file, code) in sources) {
            for (call in calls(code, Regex("""\bText\("""))) assertFalse("$file: $call", call.contains(Regex("""color = MaterialTheme\.colorScheme\.outline\b""")))
        }
        // A row being sent keeps its contrast: only its avatar is dimmed.
        val line = function(ui("MessageRow.kt"), "fun MessageLine(")
        assertEquals(1, Regex("""\.alpha\(""").findAll(line).count())
        assertTrue(line.contains(".size(AUTHOR_BOX)\n                            .alpha(if (pending) PENDING_ALPHA else 1f)"))
    }

    @Test
    fun aMessagesLinesHaveRoomForALargeFont() {
        val rows = ui("MessageRow.kt")
        assertTrue(function(rows, "private fun Header(").contains("WrappingLine(gap = 8.dp)"))
        assertTrue(function(rows, "private fun ThreadLine(").contains("WrappingLine(gap = 8.dp, modifier = Modifier.weight(1f, fill = false))"))
        assertTrue(function(rows, "private fun InThreadLine(").contains("maxLines = nameLines()"))
        assertTrue(function(ui("Attachments.kt"), "internal fun FileLines(").contains("maxLines = nameLines()"))
        assertTrue(function(ui("Attachments.kt"), "private fun PictureView(").contains("maxLines = nameLines()"))
        assertEquals(2, Regex("""size\(fontDp\(MARK_SIZE\)\)""").findAll(rows).count())
        assertTrue(function(rows, "internal fun EmojiGlyph(").contains("val size = fontDp(EMOJI_SIZE)"))
        // At the usual size one line, as before.
        assertTrue(function(ui("Common.kt"), "fun WrappingLine(").contains("content(Modifier.weight(1f, fill = false))"))
    }

    @Test
    fun theUnreadBarIsOneRowOfTwoStops() {
        val bar = function(ui("RoomScreen.kt"), "fun UnreadBarLine(")
        for (gone in listOf("FlowRow", "TextButton", "Column", "secondaryContainer")) assertFalse(gone, bar.contains(gone))
        assertTrue(bar.contains("color = MaterialTheme.colorScheme.surfaceContainer,\n        contentColor = MaterialTheme.colorScheme.onSurfaceVariant,"))
        // The words take the width the ticks leave, wrap, and are a button only where there is a place to jump to.
        val order = listOf(".weight(1f)", ".then(if (bar.canJump) Modifier.clickable(onClickLabel = jump, role = Role.Button, onClick = onJump) else Modifier)", ".heightIn(min = 48.dp)", "tr(bar.words),\n", "maxLines = 3", "contentDescription = spoken", "IconButton(onClick = onMarkRead, modifier = Modifier.size(48.dp))").map(bar::indexOf)
        assertTrue("$order", order.first() >= 0 && order == order.sorted())
        assertTrue(bar.contains("if (bar.canJump) {\n                    Icon(AppIcons.ArrowUp, contentDescription = null, tint = MaterialTheme.colorScheme.primary, modifier = Modifier.size(fontDp(18.sp)))"))
        assertTrue(bar.contains("Icon(AppIcons.DoneAll, contentDescription = str(R.string.room_timeline_mark_read)"))
        assertTrue(bar.contains("SpokenRules.unreadBar(tr(bar.title), tr(bar.words))"))
    }

    @Test
    fun theEncryptionBannerIsOneRow() {
        val code = ui("Encryption.kt")
        val banner = function(code, "fun EncryptionBannerView(")
        for (gone in listOf("FlowRow", "maxLines")) assertFalse(gone, banner.contains(gone))
        assertEquals("only Retry is a text button", 1, Regex("""\bTextButton\(""").findAll(banner).count())
        assertTrue(banner.contains("TextButton(onClick = onAction, enabled = banner.actionEnabled, modifier = place.heightIn(min = 48.dp))"))
        // The words take the width the rest leaves, are the button of the two kinds that open something, and are announced once.
        assertTrue(banner.contains("val opens = banner.kind == EncryptionBannerKind.ENTER || banner.kind == EncryptionBannerKind.SAVE\n"))
        assertTrue(banner.contains(".then(if (opens) Modifier.clickable(onClickLabel = action, role = Role.Button, onClick = onAction).heightIn(min = 48.dp) else Modifier)"))
        assertEquals(1, Regex("""liveRegion = LiveRegionMode\.Polite""").findAll(banner).count())
        val order = listOf(
            ".weight(1f)", ".then(if (opens)", "liveRegion = LiveRegionMode.Polite", "tr(banner.text)", "if (banner.kind == EncryptionBannerKind.SAVE) {", "Icon(AppIcons.Folded, contentDescription = null",
            "if (banner.later) {", "IconButton(onClick = onLater, modifier = Modifier.size(48.dp))", "Icon(AppIcons.Close, contentDescription = str(R.string.e2e_later)", "if (failed && !under) retry(Modifier)", "if (under) retry(Modifier.align(Alignment.End)",
        ).map(banner::indexOf)
        assertTrue("$order", order.first() >= 0 && order == order.sorted())
        assertTrue(function(code, "fun EncryptionBannerLine(").contains("onLater = model::later,"))
    }

    @Test
    fun anAvatarsLetterIsNotRead() {
        val avatar = ui("Avatar.kt")
        for (start in listOf("private fun Letter(", "private fun Placeholder(")) {
            assertTrue(start, function(avatar, start).contains(".clearAndSetSemantics {},"))
        }
        // Only the letter's box: the presence dot beside it keeps its words.
        assertEquals(2, Regex("""clearAndSetSemantics \{\}""").findAll(avatar).count())
        assertTrue(avatar.contains("semantics { presenceLabel?.let { contentDescription = it } }"))
    }

    @Test
    fun theFieldOfTheMembersAndTheFilesScrollsWithTheRows() {
        val members = function(ui("People.kt"), "fun MembersScreen(")
        val files = function(ui("RoomDetails.kt"), "private fun FilesScreen(")
        for ((code, head, first) in listOf(
            Triple(members, "MEMBERS_HEAD", listOf("item(key = MembersHead.SEARCH) { MembersSearch(m) }", "item(key = MembersHead.ONLINE)", "item(key = MembersHead.ADMIN)")),
            Triple(files, "FILES_HEAD", listOf("item(key = FilesHead.SEARCH) { FilesSearch(core, screen.room, m) }", "item(key = FilesHead.KINDS)")),
        )) {
            assertTrue(code.contains("PagingEffect(m, listState, $head)"))
            // Nothing above the list; the rows after its head, in this order.
            val order = (listOf("LazyColumn(") + first + "items(state.hits").map { code.indexOf(it) }
            assertTrue("$order", order.first() >= 0 && order == order.sorted())
            assertFalse(code.contains("OutlinedTextField("))
            assertEquals(first.size, Regex("""\bitem\(key = """).findAll(code).count())
        }
        assertTrue(ui("People.kt").contains("private enum class MembersHead { SEARCH, ONLINE, ADMIN }\n\nprivate val MEMBERS_HEAD = MembersHead.entries.size"))
        assertTrue(ui("RoomDetails.kt").contains("private enum class FilesHead { SEARCH, KINDS }\n\nprivate val FILES_HEAD = FilesHead.entries.size"))
        // The item stays while a text is typed; only what is in it goes.
        assertTrue(members.contains("item(key = MembersHead.ADMIN) {\n                        if (state.text.isEmpty())"))
        assertTrue(function(ui("MessageSearch.kt"), "fun <T> PagingEffect(").contains("info.totalItemsCount, before))"))
    }

    @Test
    fun aRefusedNameIsSaidByItsFieldAndAboveTheButton() {
        val form = function(ui("Settings.kt"), "fun SettingsScreen(")
        assertTrue(form.contains(".fieldError(refused, answer = true),"))
        assertTrue(form.contains("supportingText = refused?.let { l -> { Text(l) } },"))
        val above = form.indexOf("above?.let { l ->\n                if (l.error) {\n                    ErrorLine(tr(l.text), live = false, modifier = Modifier.readerAnswer(l, tr(l.text)))")
        assertTrue(form.contains("val above = SettingsRules.aboveSave(state)"))
        // It pushes the button down: both come into view.
        assertTrue(form.contains("Column(Modifier.intoViewWhen(above?.text)"))
        assertTrue(above > form.indexOf("form::hideSystemMessages") && above < form.indexOf("SubmitButton("))
        val new = function(ui("NewRoom.kt"), "fun NewRoomScreen(")
        assertTrue(new.contains("val refused = nameLine?.takeIf { FormRules.nameBad(state.nameState) }"))
        assertTrue(new.contains(".fieldError(refused, answer = false),") && new.contains("FieldErrorLine(refused, answer = null)"))
        // Inside a field a live region is silent.
        for (file in listOf("Settings.kt", "NewRoom.kt")) {
            for (call in calls(ui(file), field)) assertFalse("$file: $call", call.contains("liveRegion"))
        }
    }

    @Test
    fun aListsSearchSaysItsOutcome() {
        assertTrue(function(ui("MessageSearch.kt"), "fun HitsList(").contains("OutcomeSay(m, SpokenRules.outcome(state, nothing, messages = true))"))
        assertTrue(function(ui("People.kt"), "fun MembersScreen(").contains("OutcomeSay(m, SpokenRules.outcome(state, MembersRules.nothing(state)))"))
        assertTrue(function(ui("RoomDetails.kt"), "private fun FilesScreen(").contains("OutcomeSay(m, SpokenRules.outcome(state, DetailsRules.empty(PanelKind.FILES)))"))
        // By the text and the filter the person changed, not by the query alone (a pull counts it too).
        assertTrue(function(ui("MessageSearch.kt"), "fun <T> OutcomeSay(").contains("state.text.trim() to state.filter, state.query, outcome)"))
        // The search of every room has its own status line.
        assertFalse(ui("SearchAll.kt").contains("OutcomeSay("))
        // That line and the suggestions' title stay one node, for the reader who stands on it, and what they
        // say is announced: a live line that changes within seconds is left out.
        val status = function(ui("SearchAll.kt"), "private fun StatusBlock(")
        assertFalse(status.contains("key(") || status.contains("liveRegion"))
        assertTrue(status.contains("LaunchedEffect(said) { said?.let(say) }"))
        val box = function(ui("Suggestions.kt"), "private fun SuggestBox(")
        assertFalse(box.contains("key(") || box.contains("liveRegion"))
        assertTrue(box.contains("LaunchedEffect(said) { say(said) }"))
        // A page's failure: one live region, the line's own.
        val end = function(ui("MessageSearch.kt"), "fun <T> PagedEnd(")
        assertEquals(1, Regex("liveRegion = ").findAll(end).count())
    }

    @Test
    fun aFilesRowShowsAndSaysItsDownload() {
        val row = function(ui("RoomDetails.kt"), "private fun FileListRow(")
        assertTrue(row.contains("if (state is DownloadState.Running) stateDescription = loading"))
        assertTrue(row.contains("Box(Modifier.clearAndSetSemantics {}) { DownloadRing(state, loading, Modifier.size(32.dp)) }"))
        // Not a sound's failure, which its sheet says.
        assertTrue(row.contains("SayFailure(core.failureVoices, ref, failure.takeIf { actor.tries.value > 0 }, actor.tries.value)"))
        // The line is under the row, outside its stop, and not live: it is said already.
        assertTrue(row.indexOf("failure?.let {\n        Text(") > row.indexOf("DropdownMenu("))
        assertFalse(row.contains("liveRegion") || row.contains("ErrorLine("))
        assertTrue(row.contains("onLongClickLabel = str(R.string.mobile_files_menu),"))
        assertTrue(row.contains("if (opens) {\n                        customActions = listOf("))
        for (a in listOf("CustomAccessibilityAction(save) { actor.act(FileAction.SAVE); true }", "CustomAccessibilityAction(share) { actor.act(FileAction.SHARE); true }")) assertTrue(a, row.contains(a))
    }

    @Test
    fun anInvitesOutcomeComesToThePerson() {
        val report = function(ui("Admin.kt"), "private fun ColumnScope.Report(")
        // One sentence is said, by the reader that is sent to it: the button may be off the screen by
        // then, and the same outcome twice would change no live text. The countdown is not.
        assertEquals(0, Regex("liveRegion").findAll(report).count())
        assertEquals(1, Regex("readerAnswer").findAll(report).count())
        assertTrue(report.contains(Regex("""val summary = tr\(InviteRules\.summary\(r\)\)\s+Text\(\s+summary,\s+style = [^\n]+\s+modifier = Modifier\.intoViewWhen\(r\.takeUnless \{ busy \}\)\.readerAnswer\(answer, summary\)""")))
        // The key is the answer, not its text: the same one again is said again.
        assertTrue(function(ui("Admin.kt"), "fun AddPeopleScreen(").contains("val answer = state.tries.takeUnless { state.busy }"))
        assertTrue(function(ui("Admin.kt"), "fun AddPeopleScreen(").contains("Box(Modifier.intoViewWhen(e)) { ErrorLine(tr(e), live = false, modifier = Modifier.readerAnswer(answer, tr(e))) }"))
        assertTrue(function(ui("Common.kt"), "fun Modifier.intoViewWhen(").contains("if (key == null) return@LaunchedEffect\n        if (settled) delay(SETTLE_MS)\n        requester.bringIntoView()"))
        val sheet = function(ui("RoomDetails.kt"), "fun RoomSheetHost(")
        assertTrue(sheet.contains("Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).sheetSides()"))
        assertTrue(sheet.contains("Modifier.intoViewWhen(f).padding("))
    }

    @Test
    fun whatRunsKeepsTheFocus() {
        // A disabled field, row or button loses the keyboard's place.
        val busyFields = mapOf(
            "NewRoom.kt" to listOf("readOnly = fieldReadOnly(state.busy),", "readOnly = fieldReadOnly(state.busy),", "readOnly = fieldReadOnly(!enabled),"),
            "Find.kt" to listOf("readOnly = fieldReadOnly(bar.busy),"),
            "ReportSheet.kt" to listOf("readOnly = fieldReadOnly(state.busy),"),
        )
        for ((file, lines) in busyFields) {
            assertEquals(file, lines, calls(ui(file), field).mapNotNull { c -> Regex("""readOnly = [^\n]+""").find(c)?.value })
            for (call in calls(ui(file), field)) {
                assertEquals("$file: $call", call.contains("readOnly = "), call.contains(Regex("""\benabled = fieldEnabled\(""")))
            }
        }
        assertTrue(function(ui("NewRoom.kt"), "fun NewRoomScreen(").contains("SubmitButton("))
        assertTrue(function(ui("Find.kt"), "internal fun JoinBar(").contains("SubmitButton("))
        assertTrue(function(ui("Admin.kt"), "fun AddPeopleScreen(").contains("SubmitButton("))
        assertTrue(ui("ReportSheet.kt").contains("enabled = SubmitRules.enabled(state.busy, model.canSend(state)),"))
        assertTrue(ui("ReportSheet.kt").contains("if (SubmitRules.takesTap(state.busy, model.canSend(state))) model.send()"))
        val report = function(ui("Admin.kt"), "private fun ColumnScope.Report(")
        assertTrue(report.contains("onClick = { if (SubmitRules.takesTap(busy, !waiting)) onTryAgain() },\n                enabled = SubmitRules.enabled(busy, !waiting),"))
        val rows = function(ui("Admin.kt"), "internal fun MemberActionRows(")
        assertTrue(rows.contains(Regex("""\.clickable\(role = Role\.Button\) \{\s+if \(takes\) \{""")))
        assertTrue(rows.contains("if (state.busy == a) stateDescription = busyText else if (!takes) disabled()"))
        val action = function(ui("RoomDetails.kt"), "private fun ActionRow(")
        assertTrue(action.contains("val enabled = SubmitRules.enabled(busy == action, busy == null)"))
        assertTrue(action.contains("val onTap = { if (SubmitRules.takesTap(busy == action, busy == null)) onClick() }"))
        assertTrue(action.contains("enabled = enabled, role = Role.Switch, onValueChange = { onTap() })"))
        assertTrue(action.contains("enabled = enabled, role = Role.Button, onClick = onTap)"))
        assertTrue(function(ui("RoomDetails.kt"), "private fun DetailsScreen(").contains("item(key = DetailsRules.rowKey(a))"))
    }

    @Test
    fun aSearchedRoomsActionsNameItsRoom() {
        val row = function(ui("SearchAll.kt"), "private fun ActionRow(")
        assertTrue(row.contains("if (state != null) stateDescription = state"))
        assertTrue(row.contains("val spoken = SpokenRules.ofRoom(label, room)"))
        assertTrue(row.contains("Modifier.clearAndSetSemantics { contentDescription = spoken }"))
        val groups = function(ui("SearchAll.kt"), "private fun Groups(")
        assertEquals(2, Regex("""room = item\.roomName""").findAll(groups).count())
        assertTrue(groups.contains("state = str(if (item.expanded) R.string.mobile_rooms_expanded else R.string.mobile_rooms_collapsed),"))
        assertTrue(groups.contains(".alpha(SearchAllRules.listAlpha(state))"))
    }

    @Test
    fun thePanelsLinesHaveRoomForALargeFont() {
        assertTrue(function(ui("MessageSearch.kt"), "internal fun HitRow(").contains("WrappingLine(gap = 8.dp)"))
        val member = function(ui("People.kt"), "private fun MemberLine(")
        assertTrue(member.contains("val under = LargeFont.wraps(LocalDensity.current.fontScale)"))
        assertTrue(member.contains("if (under && roles.isNotEmpty()) {"))
        assertTrue(member.contains("if (!under && roles.isNotEmpty()) {"))
        val two = function(ui("Common.kt"), "fun TwoButtons(")
        assertTrue(two.contains(Regex("""LargeFont\.wraps[^\n]+\n\s+FlowRow\([^\n]+content\(Modifier\) \}""")))
        assertTrue(two.contains("content(Modifier.weight(1f)) }"))
        assertEquals(2, Regex("""modifier = each\.heightIn\(min = 48\.dp\),""").findAll(function(ui("Admin.kt"), "private fun LinkBody(")).count())
    }

    @Test
    fun thePanelsRingsBarsAndSheetsHaveWords() {
        for (file in listOf("People.kt", "MessageSearch.kt", "Find.kt", "RoomListScreen.kt")) {
            assertFalse(file, ui(file).contains("LinearProgressIndicator("))
            assertTrue(file, ui(file).contains("LoadingBar("))
        }
        assertFalse(function(ui("Admin.kt"), "fun InviteLinkHost(").contains("LinearProgressIndicator("))
        for (start in listOf("private fun DetailsScreen(", "fun RoomSheetHost(")) assertTrue(start, function(ui("RoomDetails.kt"), start).contains("LoadingRing()"))
        val bar = function(ui("Common.kt"), "fun LoadingBar(")
        assertTrue(bar.contains("semantics { contentDescription = label }"))
        assertFalse(bar.contains("liveRegion"))
        // A sheet's name is on the sheet itself, where it takes the place of Material's "Bottom Sheet".
        for ((file, code) in sources) for (call in calls(code, Regex("""(?<!fun )\bAppSheet\("""))) assertTrue("$file: $call", call.contains("modifier = Modifier.sheetTitle("))
        assertTrue(ui("Sheets.kt").contains("fun Modifier.sheetTitle(title: String): Modifier = namedPane(title)"))
        // "Remove Alice" is not a selected thing.
        assertFalse(ui("NewRoom.kt").contains("InputChip("))
        assertTrue(ui("NewRoom.kt").contains("AssistChip("))
        // The card's head is one stop and says the presence once.
        val person = function(ui("People.kt"), "private fun Person(")
        assertTrue(person.contains("modifier = Modifier.semantics(mergeDescendants = true) {})"))
        assertTrue(person.contains("presenceLabel = null)"))
        assertEquals(2, Regex("""\bDialogText \{""").findAll(ui("Settings.kt")).count())
        assertEquals(2, Regex("""\bAlertDialog\(""").findAll(ui("Settings.kt")).count())
    }

    @Test
    fun tabLeavesTheTimelineWhoseEndMovesAway() {
        val room = ui("RoomScreen.kt")
        val messages = function(room, "private fun Messages(")
        assertTrue(messages.contains("TabMove.NEXT -> if (!composerFocus.take()) after.goOn(focus, FocusDirection.Next)"))
        assertTrue(messages.contains("TabMove.PREVIOUS -> before.goOn(focus, FocusDirection.Previous)"))
        // The two places stand on either side of the list, the button to the newest behind it.
        val order = listOf("FocusGapPlace(before)", "LazyColumn(", ".timelineKeys(focus)", "FocusGapPlace(after)", "JumpToBottom(newBelow").map { messages.indexOf(it) }
        assertTrue("$order", order.first() >= 0 && order == order.sorted())
        val keys = function(room, "private fun Modifier.timelineKeys(")
        // Tab before the row that has the focus sees it; the arrows only when nothing in it took them.
        assertTrue(keys.contains(Regex("""\.onPreviewKeyEvent \{ e ->\s+if \(e\.key != Key\.Tab\)""")))
        assertTrue(keys.contains(Regex("""\.onKeyEvent \{ e ->[^}]+?Key\.DirectionRight -> FocusDirection\.Next\s+Key\.DirectionLeft -> FocusDirection\.Previous""")))
        assertFalse(keys.contains("DirectionUp") || keys.contains("DirectionDown"))
        // No stop of its own.
        assertTrue(function(room, "private fun FocusGapPlace(").contains("focusProperties { canFocus = gap.open }.focusTarget()"))
        val composer = function(room, "private fun ComposerArea(")
        assertTrue(composer.contains("composerFocus.shown = true\n        onDispose { composerFocus.shown = false }"))
        assertTrue(composer.contains("val focus = composerFocus.field"))
        assertTrue(composer.contains(".focusRequester(focus)"))
        // Each "Edit" is seen, of the message being edited too; a restored edit or a screen made again is none.
        assertTrue(composer.contains(Regex("""var edited by remember\(composer\) \{ mutableStateOf\(editing\?\.begun\) \}\s+LaunchedEffect\(editing\?\.id, editing\?\.begun\) \{\s+val begun = editing != null && editing\.begun != 0L && editing\.begun != edited\s+edited = editing\?\.begun\s""")))
        // An edit over a field that kept the focus: the soft keyboard at a touch alone, never under a screen reader.
        assertTrue(composer.contains(Regex("""if \(begun && input\.inputMode == InputMode\.Touch && !reader\(\)\) \{\s+snapshotFlow \{ windowInfo\.isWindowFocused \}\.first \{ it \}\s+softKeyboard\?\.show\(\)""")))
        assertEquals(1, Regex("""softKeyboard\?\.show\(\)""").findAll(room).count())
    }

    @Test
    fun theKeyboardSendsAndPicks() {
        val composer = function(ui("RoomScreen.kt"), "private fun ComposerArea(")
        // A chosen suggestion first, then sending, then Tab's own meaning.
        val order = listOf(".suggestKeys(suggestions, chosen, pick)", ".ctrlEnter { submit() }", ".tabLeaves()").map { composer.indexOf(it) }
        assertTrue("$order", order.first() >= 0 && order == order.sorted())
        // Every press goes one way, with what the button was drawn for ([ButtonRules]).
        assertTrue(composer.contains("val drawn = state.button\n    val sealed = EncryptionRules.sealed(header)\n    val submit = {\n        when {\n            held -> false\n            editing == null -> session.send(composer, send, drawn, sealed)\n            else -> session.actions.save(drawn)\n        }\n    }"))
        assertEquals(2, Regex("""if \(submit\(\)\) pressed = true""").findAll(composer).count())
        assertEquals(1, Regex("""session\.send\(""").findAll(composer).count())
        assertEquals(1, Regex("""actions\.save\(""").findAll(composer).count())
        assertTrue(composer.contains("val chosen = remember(suggestions?.items) { ChosenSuggestion() }"))
        // So does what the bars' buttons do.
        assertTrue(composer.contains(".focusGoesOn(editing?.id to state.quotes.map { it.id }) { composerFocus.goOn() }"))
        assertEquals(4, Regex("""UploadsStrip\(session, header, uploadsMax\) \{ composerFocus\.goOn\(\) \}""").findAll(composer).count())
        assertTrue(function(ui("RoomScreen.kt"), "private fun Room(").contains(Regex("""Box\(Modifier\.focusGoesOn\(\(bar != null\) to \(bar\?\.canJump == true\)\) \{\s+if \(visible\) if \(jumped\) composerFocus\.take\(\) else composerFocus\.goOn\(\)\s+jumped = false\s+\}\) \{\s+bar\?\.let""")))
        val goes = function(ui("Common.kt"), "fun Modifier.focusGoesOn(")
        assertTrue(goes.contains("val had = inside\n    LaunchedEffect(content) {\n        if (!had || input.inputMode != InputMode.Keyboard) return@LaunchedEffect\n        withFrameNanos {}\n        if (inside) return@LaunchedEffect\n        if (field == null || fieldKeys()) goOn()\n        field?.takeSettled()"))
        // What the button does takes it away: the focus goes to the field.
        assertTrue(composer.contains(Regex("""LaunchedEffect\(editing == null, !held && \(state\.canSend \|\| editing != null\)\) \{\s+if \(hadButton \|\| pressed\) composerFocus\.goOn\(\)\s+pressed = false""")))
        // A screen reader's too, from every button that goes: the field's own focus stays as it is (no keyboard comes up).
        assertTrue(composer.contains("onCancel = { session.actions.cancelEdit(); composerFocus.goOn() })"))
        assertTrue(composer.contains("QuoteBar(q) { composer.removeQuote(q.id); composerFocus.goOn() }"))
        assertTrue(composer.contains("Box(Modifier.onFocusChanged { onButton = it.hasFocus }) {"))
        val save = function(ui("RoomScreen.kt"), "private fun SaveButton(")
        assertTrue(save.contains("onClick = { if (SubmitRules.takesTap(saving, enabled)) onSave() },\n        enabled = SubmitRules.enabled(saving, enabled),"))
        assertTrue(save.contains("if (saving) stateDescription = busy"))
        assertEquals(1, Regex("""\bIconButton\(""").findAll(save).count())
        val send = function(ui("Common.kt"), "fun Modifier.ctrlEnter(")
        assertTrue(send.contains("Modifier = onPreviewKeyEvent { e ->"))
        assertTrue(send.contains("if (!FocusKeys.sends(e.isCtrlPressed, e.isShiftPressed, e.isAltPressed, e.isMetaPressed)) return@onPreviewKeyEvent false"))
        assertTrue(send.contains("e.type == KeyEventType.KeyDown && e.nativeKeyEvent.repeatCount == 0"))
        assertTrue(function(ui("SendFiles.kt"), "fun SendFilesSheet(").contains(".ctrlEnter { if (agreed == null) sheet.send() }.tabLeaves()"))
    }

    @Test
    fun theSuggestionsAreChosenAndCountedWithoutTakingTheFocus() {
        val code = ui("Suggestions.kt")
        val popup = function(code, "internal fun SuggestPopup(")
        assertTrue(popup.contains("focusable = false,"))
        // A list with no room for a row is not drawn, and takes no key.
        assertTrue(popup.contains(Regex("""DisposableEffect\(chosen\) \{\s+chosen\.shown = true\s+onDispose \{ chosen\.shown = false \}""")))
        val keys = code.substring(code.indexOf("internal fun Modifier.suggestKeys("), code.indexOf("private fun SuggestionRow("))
        assertTrue(keys.contains("if (list == null || !chosen.shown || e.isShiftPressed || e.isCtrlPressed || e.isAltPressed || e.isMetaPressed) return@onPreviewKeyEvent false"))
        assertTrue(keys.contains("chosen.index = SuggestRules.move(chosen.index, list.items.size, arrow)"))
        // None chosen: Enter and Tab mean what they mean without a list.
        assertTrue(keys.contains("val item = chosen.index?.let(list.items::getOrNull) ?: return@onPreviewKeyEvent false"))
        val box = function(code, "private fun SuggestBox(")
        assertTrue(box.contains(Regex("""if \(list\.loading\) return@LaunchedEffect\s+delay\(COUNT_AFTER_MS\)\s+count = list\.items\.size""")))
        assertTrue(box.contains("if (counted != null) contentDescription = counted"))
        // Said, not a live line: TalkBack leaves out one that changes soon after it was read. With and without the title.
        assertTrue(box.contains("val said = counted ?: title\n") && box.contains("LaunchedEffect(said) { say(said) }"))
        assertTrue(box.indexOf("LaunchedEffect(said)") < box.indexOf("if (height.title)") && !box.contains("liveRegion"))
        assertTrue(box.contains("if (!whole) rows.scrollToItem(chosen)"))
        val row = function(code, "private fun SuggestionRow(")
        // The others say nothing of being chosen.
        assertTrue(row.contains("if (chosen) selected = true"))
        assertTrue(row.contains("if (chosen) Modifier.background(colors.secondaryContainer).border(2.dp, colors.primary) else Modifier"))
        assertTrue(row.contains("SuggestRules.spoken(title, second, SuggestRules.iconText(item.icon)?.let { tr(it) })"))
    }

    @Test
    fun theFilesSheetScrollsWholeAndNamesWhatFailed() {
        val files = ui("SendFiles.kt")
        val sheet = function(files, "fun SendFilesSheet(")
        val order = listOf(
            "Column(Modifier.weight(1f, fill = false).verticalScroll(rememberScrollState())) {", "str(R.string.mobile_send_files_title),\n", "FileRoute.sheetRefusal(route)",
            "key(item.key) { SheetLine(", "state.textProblem?.let", "TextField(", "if (buttonsScroll) SheetButtons(state, sheet, unencrypted = agreed != null, submit)\n            }\n            if (!buttonsScroll) SheetButtons(state, sheet, unencrypted = agreed != null, submit)",
        ).map { sheet.indexOf(it) }
        assertTrue("$order", order.first() >= 0 && order == order.sorted())
        assertFalse(files.contains("LazyColumn("))
        val buttons = function(files, "private fun SheetButtons(")
        assertTrue(buttons.contains("onClick = { if (SubmitRules.takesTap(state.sending, state.canSend)) submit() },\n            enabled = SubmitRules.enabled(state.sending, state.canSend),"))
        assertTrue(function(files, "fun AttachSheet(").contains("modifier = Modifier.sheetTitle(str(R.string.mobile_attach_button)), "))
        val line = function(files, "private fun UploadLineView(")
        // Live the first time; refused again on "Retry" a screen reader goes to it, also to the same sentence.
        assertTrue(line.contains("ErrorLine(reason, spoken = spoken, live = !retried, modifier = if (retried) Modifier.readerAnswer(refused, spoken) else Modifier)"))
        // That it may have been sent stands behind the reason, shown and spoken.
        assertTrue(line.contains("val reason = listOfNotNull(problemText(failed), line.maybe?.let { tr(it) }).joinToString(\" \")\n                val spoken = SpokenRules.about(line.name, reason)"))
        // Only what answers the try at once: an upload that was seen to run and then fails leaves the reader where it is.
        assertTrue(line.contains("LaunchedEffect(tries) {") && line.contains("snapshotFlow { failure }.first { it == null }\n        }\n        answered = tries\n"))
        assertTrue(line.contains(Regex("""if \(under\) \{\s+FlowRow\([^\n]+\{ FailedUploadButtons\(""")))
        assertTrue(line.contains("if (!under) FailedUploadButtons(line, busy, rests, session, onPress)"))
        val two = files.substring(files.indexOf("private fun FailedUploadButtons("))
        // While its call runs a button stays on; its row's change hands the focus on.
        // "Retry" alone is off, while the room's keys load.
        assertEquals(1, Regex("""enabled = """).findAll(line + two).count())
        assertTrue(two.contains("}, enabled = !rests, modifier = said) {\n        Text(str(R.string.room_timeline_retry)"))
        assertTrue(line.contains("if (!busy) session.cancelUpload(line.id) }"))
        for (call in listOf("retryUpload", "discardUpload")) assertTrue(call, two.contains("if (!busy) {\n            onPress()\n            session.$call(line.id)\n        }"))
        assertTrue(function(files, "fun UploadsStrip(").contains("Box(Modifier.focusGoesOn(lines.map { it.id to (it.failed != null) }, lost = onLeft)) {\n        if (lines.isEmpty()) return@Box"))
        assertTrue(two.contains("Text(str(R.string.room_timeline_retry), modifier = Modifier.semantics { contentDescription = retry })"))
        assertTrue(two.contains("Text(str(R.string.room_timeline_discard), modifier = Modifier.semantics { contentDescription = discard })"))
    }

    @Test
    fun whatHappensInARoomIsSaid() {
        val room = ui("RoomScreen.kt")
        val screen = function(room, "private fun Room(")
        assertTrue(screen.contains("SayFailedSends(session, visible)"))
        assertTrue(screen.contains(Regex("""onMarkRead = \{\s+jumped = false\s+onMarkRead\(\)\s+\}\)""")))
        assertTrue(screen.contains(Regex("""if \(composer\.addQuote\(q\)\) \{\s+say\(resolver\.resolve\(text\("room_composer\.quoting", "user" to q\.author\)\)\)\s+if \(input\.inputMode == InputMode\.Keyboard\) quoted\+\+""")))
        assertTrue(screen.contains("LaunchedEffect(quoted) { if (quoted > 0 && composerFocus.take()) composerFocus.stop.takeReturned() }"))
        val failed = function(room, "private fun SayFailedSends(")
        // Nothing is spoken for a stopped window: what fails meanwhile waits.
        assertTrue(failed.contains("LaunchedEffect(session, visible, say, resolver) {\n        if (!visible) return@LaunchedEffect\n"))
        assertTrue(failed.contains("combine(session.timeline.filterNotNull(), session.failures.retries) { t, _ -> t }.collect { t ->"))
        assertTrue(failed.contains("if (failed.isNotEmpty()) say(SpokenRules.notSent(failed, t.header.send, resolver::resolve))"))
        val marked = function(room, "private fun sayMarkedRead(")
        assertTrue(marked.contains("rememberUpdatedState(!bar && visible)"))
        // The bar goes: a screen reader goes on to the field, after what is said.
        assertTrue(marked.contains("snapshotFlow { gone }.first { it } } != null) {\n            say(done)\n            onSaid()"))
        val messages = function(room, "private fun Messages(")
        assertTrue(messages.contains(Regex("""if \(revealing\) \{\s+delay\(SAY_LOADING_MS\)\s+say\(loadingOlder\)""")))
        // Only while the room is visible; the number alone, never a name or a text.
        assertTrue(messages.contains("LaunchedEffect(memory, roomVisible, say, resolver) {\n        if (!roomVisible) return@LaunchedEffect"))
        assertTrue(messages.contains("say(resolver.resolve(ThreadRules.newBelow(memory.arrivals.take(core.clock()), session.thread != null)))"))
        assertTrue(messages.contains("reached = item.row.id == reached,"))
        assertTrue(function(ui("MessageRow.kt"), "fun MessageLine(").contains("LaunchedEffect(reached, row.id) {\n        if (reached && session.takeAnnouncement(row.id) && "))
        val jump = function(room, "private fun JumpToBottom(")
        assertTrue(jump.contains("modifier = modifier.semantics { contentDescription = label })"))
        assertEquals(2, Regex("contentDescription = null").findAll(jump).count())
        assertTrue(jump.contains("Badge { Text(newBelow.toString(), modifier = Modifier.clearAndSetSemantics {}) }"))
    }

    @Test
    fun aRoomsTitleSaysThePresenceOnceAndGrows() {
        val title = function(ui("RoomScreen.kt"), "fun RoomTitle(")
        assertTrue(title.contains("presenceLabel = presence?.takeIf { topic != null }?.let"))
        assertTrue(title.contains("maxLines = LargeFont.titleLines(LocalDensity.current.fontScale),"))
        assertTrue(title.contains("modifier = Modifier.size(fontDp(12.sp)),"))
        assertTrue(function(ui("RoomScreen.kt"), "private fun ThreadHeadLine(").contains("LoadingRing(label = str(R.string.room_timeline_loading), size = 18.dp, strokeWidth = 2.dp)"))
    }

    @Test
    fun everyScreensPaneIsNamedAndReadWhole() {
        val shell = ui("AppShell.kt")
        assertTrue(shell.contains(".pane(SpokenRules.paneTitle(Screen.Home(entry.serverId), names, resolve = texts::resolve)),"))
        assertTrue(shell.contains("val title = SpokenRules.paneTitle(screen, names, placeholder = twoPanes, resolve = texts::resolve)\n"))
        assertTrue(shell.contains(Regex("""\.pane\(null\)\s+\.then\(if \(title != null\) Modifier\.namedPane\(title\) else Modifier\),""")))
        // A window's title never changes: TalkBack keeps the reader's place by it. The pane is told again when its window is back, and when the keyboard of the screen before has gone.
        for ((file, code) in sources) assertFalse(file, code.contains(Regex("""activity\.title = |\bsetTitle\(""")))
        val named = function(ui("Common.kt"), "fun Modifier.namedPane(")
        assertTrue(named.contains("left = false\n            view.tellPane(now)\n            back.come()") && named.contains("left = true\n            back.leave()"))
        assertTrue(named.contains("delay(WINDOWS_MS)\n        view.tellPane(title)"))
        // Whether TalkBack finds the place by it is a race: the reader is put back too, once, also from the field that has the input focus
        // (a sheet closed over the soft keyboard), and not where a stop was asked for meanwhile or a finger came to something.
        val back = ui("Common.kt").substringAfter("private class ReaderReturn(").substringBefore("\n}\n")
        assertTrue(back.contains("SpokenRules.readerBack(seen = now != null, kept = now == place, asked = asks != readerAsks, touched = touched) ?: continue") && back.contains("            break\n        }\n        kept = null"))
        assertTrue(back.contains("TYPE_VIEW_HOVER_ENTER) touched = true") && back.contains("fun leave() {\n        touched = false"))
        assertTrue(named.contains("semantics { paneTitle = title }"))
        assertTrue(function(ui("Common.kt"), "fun rememberSay(").contains("announceForAccessibility(it.inAppLanguage(view.context))"))
        val pane = function(shell, "private fun Modifier.pane(")
        assertTrue(pane.contains("isTraversalGroup = true\n    if (title != null) paneTitle = title"))
        // The terms have a window of their own.
        assertTrue(function(ui("TermsScreen.kt"), "fun TermsWindow(").contains("modifier = if (title != null) Modifier.namedPane(title) else Modifier,"))
        // Only a change of a name recomposes the shell, not each timeline.
        assertTrue(function(shell, "private fun <T> timelineText(").contains("?.map { of(it) }?.distinctUntilChanged()"))
        // A sentence that is the title is not live too.
        assertTrue(shell.contains("ErrorLine(tr(screen.error), live = false)"))
        assertTrue(ui("HomeScreen.kt").contains("ErrorLine(tr(SpokenRules.failed(error)), live = false)"))
        assertEquals(2, sources.values.sumOf { Regex("live = false\\)").findAll(it).count() })
        // "New" is read before the rows.
        assertTrue(function(ui("RoomListScreen.kt"), "private fun Rooms(").contains("Modifier.fillMaxSize().semantics { traversalIndex = 1f },"))
    }

    @Test
    fun theBarsTitlesAreHeadings() {
        val shell = ui("AppShell.kt")
        assertTrue(function(shell, "private fun WorkspaceMenu(").contains("role = Role.Button) { open = true }.semantics { heading() }.padding(4.dp),"))
        val title = "maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.semantics { heading() })"
        assertTrue(function(shell, "private fun Switcher(").contains("Text(title, $title"))
        assertTrue(function(shell, "private fun ScreenBar(").contains("Text(screen.opening.title, $title"))
        assertTrue(function(ui("RoomScreen.kt"), "fun RoomTitle(").contains(".semantics(mergeDescendants = true) { heading() }"))
        assertTrue(ui("RoomScreen.kt").substringAfter("fun ThreadTitle(").contains("Text(info?.let { tr(it.title) } ?: \"\", $title"))
        assertTrue(function(ui("ThreadListScreen.kt"), "fun ThreadListTitle(").contains("Text(str(R.string.room_header_threads), $title"))
        assertTrue(function(ui("SelectTextScreen.kt"), "fun SelectTextTitle(").contains("Text(str(R.string.mobile_room_select_text_title), $title"))
        assertTrue(function(shell, "private fun ScreenBar(").contains("title = { SelectTextTitle(screen.text.author) },"))
        assertTrue(function(ui("LoginScreen.kt"), "fun LoginScreen(").contains("style = MaterialTheme.typography.headlineSmall, modifier = Modifier.readerStop(top).semantics { heading() })"))
    }

    @Test
    fun theConnectionHasOneVoice() {
        val shell = ui("AppShell.kt")
        assertTrue(shell.contains("if (entry != null && timed != null && screen !is Screen.AddServer) key(entry) { ConnectionSay(entry, timed) }"))
        assertEquals(1, sources.values.sumOf { calls(it, Regex("""\bConnectionSay\(""")).size })
        val strip = ui("ConnectionStrip.kt")
        assertFalse(strip.contains("liveRegion"))
        assertFalse(ui("HomeScreen.kt").contains("liveRegion"))
        val say = function(strip, "internal fun ConnectionSay(")
        assertTrue(say.contains("val key = remember(said, timed.snapshot, taps) { said.key(timed.snapshot) }\n    LaunchedEffect(said, key) {\n        delay(key.waitMs ?: return@LaunchedEffect)\n        if (said.next(key))"))
        // Kept with the account: a rotation says nothing again.
        assertTrue(say.contains("val said = entry.connectionSaid"))
        val retry = function(strip, "internal fun RetryButton(")
        assertTrue(retry.contains("core.reconnect(entry.serverId)\n            if (onTap == null) entry.connectionSaid.tapped()\n            say(connecting)"))
        // The strip's two forms and the account screen.
        assertEquals(2, calls(strip, Regex("""\bRetryButton\(""")).size)
        assertEquals(1, calls(ui("HomeScreen.kt"), Regex("""\bRetryButton\(""")).size)
        // At a large font the button goes under the sentence, whole and at the end side.
        assertTrue(strip.contains("if (line.retry && LargeFont.wraps(LocalDensity.current.fontScale)) {"))
        assertTrue(strip.contains(Regex("""FlowRow\([^\n]+\{\s+Sentence\(line\)\s+Box\(contentAlignment = Alignment\.CenterEnd, modifier = Modifier\.weight\(1f\)\) \{\s+RetryButton\(core, entry, Modifier\.width\(IntrinsicSize\.Max\)\)""")))
        val sentence = function(strip, "private fun Sentence(")
        // The sentence with its reason, drawn by the same function, holds the room of the words, which stand together in its middle.
        assertTrue(sentence.contains(Regex("""Box\(modifier, contentAlignment = Alignment\.CenterStart\) \{[^{]+line\.textRoom\?\.let \{ Words\(tr\(it\), line, Modifier\.alpha\(0f\)\.clearAndSetSemantics \{\}\) \}\s+Words\(tr\(line\.text\), line\)\s+\}""")))
        val words = function(strip, "private fun Words(")
        assertTrue(words.contains("maxLines = LargeFont.stripLines(LocalDensity.current.fontScale),"))
        // The longest countdown holds the detail's: in the same place and style, neither seen nor read.
        assertTrue(words.contains(Regex("""line\.detail\?\.let \{ detail ->\s+Box \{\s+[^\n]*\n\s+line\.detailRoom\?\.let \{ Text\(tr\(it\), style = MaterialTheme\.typography\.bodySmall, modifier = Modifier\.alpha\(0f\)\.clearAndSetSemantics \{\}\) \}\s+Text\(tr\(detail\), style = MaterialTheme\.typography\.bodySmall\)""")))
    }

    @Test
    fun theRoomListsRowsAndSectionsSayWhatTheyAre() {
        val list = ui("RoomListScreen.kt")
        val row = function(list, "private fun RoomLine(")
        assertTrue(row.contains("role = Role.Button,\n                onClickLabel = str(R.string.sidebar_thread_open_room),"))
        assertTrue(row.contains("maxLines = LargeFont.titleLines(scale),"))
        assertTrue(row.contains("if (!timeBelow) time?.let { RowTime(it) }"))
        assertTrue(row.indexOf("if (timeBelow) time?.let { RowTime(it) }") > row.indexOf("row.preview"))
        val header = function(list, "private fun SectionHeader(")
        assertTrue(header.contains(".clickable(role = Role.Button, onClickLabel = label, onClick = onToggle)\n            .semantics {\n                heading()\n                stateDescription = state\n"))
        assertTrue(header.contains("if (header.folded) R.string.mobile_rooms_collapsed else R.string.mobile_rooms_expanded"))
        assertTrue(header.contains("RowRules.badgeKindText(it.tone)"))
        assertEquals(2, Regex("""Modifier\.markWords\(description, kind\)""").findAll(header).count())
        assertTrue(row.contains(".markWords(description, kind)"))
        assertTrue(list.contains("fun Modifier.markWords(description: String, kind: String?): Modifier = clearAndSetSemantics {\n    contentDescription = description\n    kind?.let { stateDescription = it }"))
        assertEquals(2, Regex("""maxLines = nameLines\(\)""").findAll(function(ui("AppShell.kt"), "private fun WorkspaceItems(")).count())
    }

    /**
     * The list is laid out from the bottom: without an order of its own the reader's tree has the
     * newest row first, and TalkBack skips the rows after one with several stops inside.
     */
    @Test
    fun aRoomIsReadFromTopToBottom() {
        val room = ui("RoomScreen.kt")
        assertEquals(1, sources.values.sumOf { Regex("""reverseLayout = true""").findAll(it).count() })
        assertTrue(room.contains(Regex("""itemsIndexed\(view\.items, [^\n]+\{ index, item ->[^{}]+?\bBox\(Modifier\.zIndex\(TimelineRules\.rowOrder\(index\)\)\.onFocusChanged \{ [^}]+ \}\.then\(here\)\) \{\s+when \(item\) \{""")))
    }

    /** A screen reader's place that goes with the screen or the control: where it goes on. */
    @Test
    fun aScreenReaderGoesOnWhereItWas() {
        val common = ui("Common.kt")
        val stop = common.substringAfter("class ReaderStop(").substringBefore("\n}\n")
        // Only for one that explores by touch: nothing moves for anyone else.
        assertEquals(6, Regex("""if \(!reader\(\)(?: \|\| \S+)?\) return""").findAll(stop).count())
        // An edit begins as its menu closes: the reader goes to the field after TalkBack chose its place in the window.
        assertTrue(stop.contains("view.hasWindowFocus() && at() != null }") && ui("RoomScreen.kt").contains("if (begun) composerFocus.stop.takeReturned()"))
        assertTrue(function(common, "fun Modifier.readerAnswer(").contains("if (!reader()) liveRegion = LiveRegionMode.Polite"))
        // One that could not be sent is told the sentence.
        assertTrue(stop.contains("if (!take() && reader()) say()"))
        // The rooms came and took "Retry now" away: not to Back, where a tap would end the share.
        assertTrue(ui("PickRoom.kt").contains("if (went && back != null) top.takeFrom(back)"))
        // Under a long list the title is not there: to the field, which always is.
        assertTrue(ui("PickRoom.kt").contains("val stays: (ReaderStop) -> Unit = { gone -> if (!top.takeAtOnce(gone)) bar?.stop?.takeAtOnce(gone) }"))
        // One that stands here already is not moved: the title would be read twice.
        assertTrue(stop.substringAfter("suspend fun takeFrom(").substringBefore("\n    }").contains("if (!reader() || stands()) return"))
        assertTrue(function(common, "fun Modifier.readerAnswer(").contains("LaunchedEffect(key) { if (key != null) stop.takeOr { say(text) } }"))
        val shell = ui("AppShell.kt")
        assertTrue(shell.contains("if (twoPanes && !first) backStop.takeLost()"))
        assertTrue(shell.contains("LocalBackStop provides backStop"))
        assertTrue(function(ui("Attachments.kt"), "private fun PictureView(").contains("Modifier.readerBackFrom(p.fullUrl ?: p.url, media.card).tap("))
        assertTrue(function(ui("RoomDetails.kt"), "private fun FileListRow(").contains(".readerBackFrom(row.url)"))
        val viewer = function(ui("ViewerScreen.kt"), "fun ViewerScreen(")
        assertTrue(viewer.contains("OnBlack(tr(state.error), live = tries == 0 || !reader(), modifier = Modifier.readerStop(failureStop))"))
        // The same for a picture that cannot be shown for now.
        assertTrue(viewer.contains("OnBlack(str(R.string.mobile_viewer_not_now), live = tries == 0 || !reader(), modifier = Modifier.readerStop(failureStop))"))
        assertTrue(viewer.contains("LaunchedEffect(failed, notNow, tries) {"))
        // The try is noted whatever shows: the wait is the old failure's alone.
        assertTrue(viewer.contains(Regex("""val again = tried != tries\s+tried = tries\s+if \(why == null \|\| tries == 0\) return@LaunchedEffect\s+if \(again\) delay\(TRY_MS\)\s+failureStop\.takeOr \{ say\(why\) \}""")))
    }

    @Test
    fun theKeyboardComesBackToTheRoomsRow() {
        val shell = ui("AppShell.kt")
        assertTrue(shell.contains("SideEffect {\n            lastRoom.seen(screen, twoPanes)\n            lastMedia.seen(screen)\n        }"))
        assertTrue(shell.contains("LocalLastRoom provides lastRoom"))
        val list = ui("RoomListScreen.kt")
        val back = function(list, "private fun backRow(")
        assertTrue(back.contains("val room = lastRoom.take(serverId)\n        if (room == null || input.inputMode != InputMode.Keyboard) return@LaunchedEffect"))
        // The list's state is older than its screen: not its layout of before.
        assertTrue(back.indexOf("withFrameNanos {}") in 0 until back.indexOf("listState.layoutInfo"))
        val row = function(list, "private fun RoomLine(")
        // Once: not again when the row scrolls back in.
        assertTrue(row.contains("focus.requestFocus()\n        back.value = null"))
        assertTrue(row.indexOf(".focusRequester(focus)") in 0 until row.indexOf(".combinedClickable("))
        assertEquals(1, Regex("""back = back\.takeIf \{ it\.value == item\.key \}""").findAll(list).count())
        assertEquals(1, Regex("""back = back\.takeIf \{ it\.value == line\.key \}""").findAll(list).count())
    }

    @Test
    fun theOtherSearchesSayTheirOutcomeToo() {
        val list = ui("RoomListScreen.kt")
        val screen = function(list, "fun RoomListScreen(")
        // Kept above the rows, from an empty field on: the first text counts as a change.
        assertTrue(screen.contains("val outcome = remember(entry, search == null) { OutcomeWatch(search?.filter.orEmpty().trim(), null) }"))
        assertTrue(screen.contains("if (search?.filter.isNullOrBlank()) OutcomeSayBy(outcome, \"\", null, null)"))
        assertTrue(function(list, "private fun SearchRooms(").contains("OutcomeSayBy(outcome, filter.trim(), null, SearchLines.outcome(lines))"))
        assertTrue(function(ui("Find.kt"), "private fun DirectoryRows(").contains("state.tab?.let { OutcomeSay(m, it to state.text.trim(), state.query, DirectoryRules.outcome(state)) }"))
        assertTrue(function(ui("ThreadListScreen.kt"), "private fun ThreadList(").contains("OutcomeSay(session, state.listed.filter to state.listed.text.trim(), state.generation, ThreadListRules.outcome(state))"))
        // The keyboard's Search key: the list follows the typing already.
        for ((file, start) in listOf("AppShell.kt" to "private fun SearchBar(", "Find.kt" to "private fun DirectorySearch(")) {
            assertTrue(file, function(ui(file), start).contains("keyboardActions = KeyboardActions(onSearch = { keyboard?.hide() }),"))
        }
    }

    @Test
    fun aFoundRowSaysItsMarkOnceAndASortItsOrder() {
        val find = ui("Find.kt")
        for (start in listOf("internal fun FoundLineLayout(", "private fun DirectoryLine(")) {
            val row = function(find, start)
            assertTrue(start, row.contains(".semantics(mergeDescendants = true) {}"))
            assertFalse(start, row.contains("stateDescription"))
        }
        val sort = function(find, "private fun DirectorySort(")
        assertTrue(sort.contains("SpokenRules.chosenOrder(str(R.string.mobile_new_chosen), order)"))
        assertTrue(sort.contains("if (selected) stateDescription = chosen"))
        assertTrue(function(ui("ThreadListScreen.kt"), "private fun ThreadRow(").contains(Regex("""lastReply\(time\(ms\)\)\),[^)]+?maxLines = nameLines\(\)""")))
        assertTrue(function(ui("MessageRow.kt"), "fun ThreadMarkDot(").contains(".semantics { contentDescription = label },"))
    }

    @Test
    fun progressIsLiveOnlyAfterARetryWithoutANewTitle() {
        val progress = function(ui("Common.kt"), "fun Progress(")
        assertTrue(progress.startsWith("fun Progress(label: String, live: Boolean = false)"))
        assertTrue(progress.contains("if (live) Modifier.semantics(mergeDescendants = true) { liveRegion = LiveRegionMode.Polite } else Modifier"))
        assertTrue(function(ui("Find.kt"), "fun OpeningScreen(").contains("Progress(str(R.string.mobile_find_opening), live = screen.opening.again)"))
    }

    @Test
    fun signingOutKeepsItsButton() {
        val home = ui("HomeScreen.kt")
        val out = function(home, "private fun LogoutButton(")
        assertTrue(out.contains("busyLabel = str(R.string.mobile_account_signing_out),\n        busy = signingOut,\n        enabled = true,\n        onClick = { if (leave == null) core.askLogout(serverId) },"))
        assertTrue(out.contains("outlined = true,"))
        assertFalse(home.contains("enabled = !signingOut"))
    }

    @Test
    fun aNoticeWithAnActionStays() {
        val messages = function(ui("AppShell.kt"), "private fun Messages(")
        assertTrue(messages.contains("if (SheetRules.noticeStays(action != null, reader(), input.inputMode == InputMode.Keyboard)) SnackbarDuration.Indefinite else SnackbarDuration.Long"))
        assertTrue(messages.contains("withDismissAction = true"))
    }

    /** Under a screen reader a field given the focus unasked opens the soft keyboard: the reader itself is sent there. */
    @Test
    fun noFocusGoesOnToAFieldUnasked() {
        val form = Regex("""focusGoesOn\((.+)\) \{ (passwordFocus|codeFocus|proof|field)\.requestFocus\(\) \}""")
        val found = sources.values.flatMap { form.findAll(it).toList() }
        assertEquals(4, found.size)
        // Or, after a refusal, to the line that says it.
        for (f in found) assertTrue(f.value, f.groupValues[1].contains(Regex("""field = (if \([^)]+\) errorStop else )?\w*[sS]top$""")))
        for ((file, code) in sources) for (line in code.lines()) {
            if (line.contains("lost = { field.requestFocus() }")) assertTrue("$file: $line", line.contains("field = if (s.error != null) errorStop else fieldStop"))
        }
    }

    /** A field that was disabled while its form is sent would drop the keyboard's focus, and a button too. */
    @Test
    fun theFormsKeepTheirFieldsAndButtonsWhileTheyAreSent() {
        for (file in listOf("LoginScreen.kt", "AddServerScreen.kt", "CredentialSheet.kt", "DeleteAccountSheet.kt", "Encryption.kt", "StatusSheet.kt")) {
            for (call in calls(ui(file), field)) {
                val enabled = Regex("""\benabled = ([^\n]+),""").find(call)?.groupValues?.get(1)
                // On while it is sent for a keyboard; at a touch off, or the soft keyboard would come up again.
                assertTrue("$file: $call", enabled != null && Regex("""(options\.canSend && )?fieldEnabled\([^)]+\)""").matches(enabled))
            }
        }
        assertTrue(ui("Common.kt").contains("SubmitRules.fieldEnabled(busy, keyboard = LocalInputModeManager.current.inputMode == InputMode.Keyboard, reader = rememberTouchExploration()())"))
        // Read-only only where no reader explores, and the edit refused in any case.
        for ((file, code) in sources) for (call in calls(code, field)) {
            val busy = Regex("""readOnly = ([^\n]+),""").find(call)?.groupValues?.get(1)?.takeIf { it != "true" } ?: continue
            assertTrue("$file: $call", busy.startsWith("fieldReadOnly("))
            assertTrue("$file: $call", call.contains(Regex("""if \((!locked|!bar\.busy|editing|!state\.(busy|sending)|enabled|!saving \|\| it\.text == value\.text|!model\.type\(fitted\))\)""")))
        }
        // The cursor and the end of the keyboard's underline are no edit; only an edit goes on.
        assertTrue(ui("RoomScreen.kt").contains(Regex("""if \(!saving \|\| it\.text == value\.text\) value = it\s+if \(!saving\) \{\s+pressed = false\s+composer\.edit\(""")))
        assertTrue(ui("SendFiles.kt").contains(Regex("""if \(!state\.sending \|\| it\.text == value\.text\) value = it\s+if \(!state\.sending\) sheet\.setText\(it\.text\)""")))
        assertTrue(ui("RoomScreen.kt").contains("fun take(): Boolean = shown && keys() && field.requestFocus()"))
        val login = ui("LoginScreen.kt")
        // What a refusal empties turns the button off: the keyboard goes to it.
        for (f in listOf("password", "code")) assertTrue(f, login.contains(".focusGoesOn(SubmitRules.enabled(locked, complete), field = if (error != null) errorStop else ${f}Stop) { ${f}Focus.requestFocus() }"))
        assertEquals(1, Regex("""\.focusRequester\(codeFocus\)""").findAll(login).count())
        assertEquals(1, Regex("""\.focusRequester\(focus\)""").findAll(login).count())
        assertTrue(login.contains(Regex("""locked,\s+passwordFocus,\s+passwordStop,""")) && login.contains("locked, codeFocus, codeStop, refused,"))
        val credentials = ui("CredentialSheet.kt")
        // At once, as in "Send files": on the sheet's handle a second Enter closes it.
        assertTrue(credentials.contains("val on = SubmitRules.enabled(s.sending, canSubmit)") && credentials.contains("FocusGoesAtOnce(on, onSubmit) { proof.requestFocus() }"))
        assertTrue(credentials.contains(".onFocusChanged { onSubmit.now = it.hasFocus }.focusGoesOn(on, field = if (s.fieldError != null) errorStop else proofStop) { proof.requestFocus() }"))
        assertTrue(credentials.contains("if (CredentialRules.showsProof(factor, s.code)) Modifier else Modifier.focusRequester(focus).readerStop(stop)"))
        assertTrue(credentials.contains("ime, onDone, errorStop, focus, stop)"))
        assertTrue(credentials.contains("val modifier = Modifier.fillMaxWidth().focusRequester(focus).then(if (stop != null) Modifier.readerStop(stop) else Modifier).semantics"))
        val unlock = function(ui("Encryption.kt"), "private fun UnlockSheet(")
        assertTrue(unlock.contains("enabled = on, modifier = each.heightIn(min = 48.dp).focusGoesOn(on, field = if (s.said != null) errorStop else stop) { field.requestFocus() })"))
        assertTrue(unlock.contains(Regex("""Box\(Modifier\.focusRequester\(field\)\) \{\s+PassphraseField\(""")))
        assertEquals(2, Regex("""readOnly = fieldReadOnly\(locked\),""").findAll(login).count())
        assertTrue(function(login, "private fun SecretField(").contains("InputTransformation { if (held) revertAllChanges() }"))
        assertTrue(ui("AddServerScreen.kt").contains("readOnly = fieldReadOnly(!editing),"))
        assertTrue(ui("StatusSheet.kt").contains("readOnly = fieldReadOnly(state.busy != null),"))
        assertEquals(3, calls(login, Regex("""\bSubmitButton\(""")).size)
        assertEquals(2, calls(ui("AddServerScreen.kt"), Regex("""\bSubmitButton\(""")).size)
        assertEquals(1, calls(ui("CredentialSheet.kt"), Regex("""\bSubmitButton\(""")).size)
        assertTrue(ui("CredentialSheet.kt").contains("enabled = on,"))
        assertEquals(3, Regex("""(enabled|val on) = SubmitRules\.enabled\(s\.(busy|saving), """).findAll(ui("Encryption.kt")).count())
        val status = function(ui("StatusSheet.kt"), "private fun SheetBody(")
        assertTrue(status.contains("val enabled = model.offersWrites(state)"))
    }

    @Test
    fun theSignInSaysWhatItDoesAndWhyItFailed() {
        val login = ui("LoginScreen.kt")
        // Above the button of each form, or at the top where there is none.
        assertTrue(function(login, "fun LoginScreen(").contains("if (LoginRules.errorAt(login) == LoginErrorAt.TOP) FormError(error)"))
        for (start in listOf("private fun PasswordForm(", "private fun TwoFactorPanel(")) {
            assertTrue(start, function(login, start).contains(Regex("""FormError\(error, errorStop\)\n\s+SubmitButton\(""")))
        }
        // A screen reader goes to it: a live line is said by the phone's voice, and the same one within seconds not at all.
        assertTrue(ui("AddServerScreen.kt").contains("error?.let { ErrorLine(it, live = false, modifier = Modifier.readerAnswer(p, it)) }"))
        assertTrue(function(login, "private fun BrowserPanel(").contains("FormError(error)"))
        assertTrue(function(login, "private fun FormError(").contains("Box(Modifier.intoViewWhen(error)) { ErrorLine(tr(error), live = stop == null, modifier = if (stop != null) Modifier.readerAnswer(error, tr(error), stop) else Modifier) }"))
        assertTrue(function(login, "private fun Notice(").contains("liveRegion = LiveRegionMode.Polite"))
        assertTrue(function(login, "private fun OptionsPanel(").contains("key(failures) { ErrorLine("))
        assertTrue(function(login, "private fun OptionsPanel(").contains("if (retriedAfter == failures && options != null) top.take()"))
        // "Retry" shows its work only to who needs the button to stay.
        assertTrue(function(login, "private fun OptionsPanel(").contains("busy = locked && retriedAfter != null && fieldEnabled(busy = true),"))
        // The panels that take the form's place, and their titles; the two-factor one's is where a reader is sent.
        assertTrue(function(login, "private fun TwoFactorPanel(").contains("LaunchedEffect(title) { title.takeSettled() }"))
        assertEquals(1, Regex("""semantics \{ paneTitle = title \}""").findAll(login).count())
        assertEquals(3, Regex("""\bheading\(\)""").findAll(login).count())
        // The keyboard's key: the button is not where the focus is.
        assertTrue(login.contains("if (SubmitRules.takesTap(locked, complete)) say(signingIn)"))
        assertTrue(login.contains("if (SubmitRules.takesTap(locked, complete)) say(checking)"))
        assertTrue(ui("AddServerScreen.kt").contains("say(probing)"))
        // A password manager knows each field.
        assertTrue(login.contains("contentType = ContentType.Username + ContentType.EmailAddress"))
        assertTrue(login.contains("val hint = ContentType(LoginRules.codeHint(prompt.method))"))
        assertTrue(function(login, "private fun SecretField(").contains("takeIf { state.text.isEmpty() }"))
        assertTrue(login.contains("if (LoginRules.saysExpiry(it)) Modifier.semantics { liveRegion = LiveRegionMode.Polite } else Modifier"))
        assertTrue(login.contains("if (resending) stateDescription = sending"))
        val add = ui("AddServerScreen.kt")
        assertTrue(add.contains(".fieldError(error, answer = true),"))
        assertTrue(add.contains(Regex("""info\.siteName,\s+style = [^\n]+\s+modifier = Modifier\.readerAnswer\(info\.takeIf \{ it\.existingServerId == null \}, info\.siteName\)\.semantics \{ heading\(\) \}""")))
        assertTrue(add.contains("spoken = spoken, live = false, modifier = Modifier.readerAnswer(info, spoken))"))
    }

    @Test
    fun theButtonsOfTheFormsWrapAtALargeFont() {
        for (file in listOf("LoginScreen.kt", "AddServerScreen.kt", "Encryption.kt")) {
            for (row in rows(ui(file))) {
                val buttons = Regex("""\b(Text|Outlined|Submit)?Button\(""").findAll(row).count()
                assertTrue("$file: $row", buttons < 2)
            }
        }
        // A header over several lines counts too.
        val two = "    Row(\n        verticalAlignment = Alignment.CenterVertically,\n        modifier = Modifier.padding(4.dp),\n    ) {\n        Button(a) {}\n        Button(b) {}\n    }\n"
        assertEquals(1, rows("\n$two").size)
        assertEquals(1, rows("\n    Row(Modifier.width(4.dp)) {\n        Button(a) {}\n    }\n").size)
        assertEquals(6, rows(ui("Encryption.kt")).size)
        assertEquals(3, Regex("""TwoButtons \{ each ->""").findAll(ui("Encryption.kt")).count())
        assertEquals(6, Regex("""modifier = each\.heightIn\(min = 48\.dp\)""").findAll(ui("Encryption.kt")).count())
    }

    @Test
    fun aSecretsToggleIsAButtonAndItsErrorIsReadOnce() {
        for (file in listOf("CredentialSheet.kt", "Encryption.kt")) {
            assertFalse(file, ui(file).contains("IconToggleButton"))
            assertTrue(file, ui(file).contains("contentDescription = tr(EncryptionRules.toggleLabel(shown))"))
            assertTrue(file, ui(file).contains(".fieldError(error, answer = refused != null)"))
            assertTrue(file, ui(file).contains("error?.let { { FieldErrorLine(it, refused, errorStop) } }"))
            assertTrue(file, ui(file).contains("if (s.cleared && !s."))
        }
        assertTrue(ui("ProfileScreen.kt").contains("error?.let { FieldErrorLine(it, answer = null) }"))
        assertTrue(function(ui("Common.kt"), "fun ClearedLine(").contains("Modifier.readerAnswer(true.takeIf { seen }, cleared)"))
        assertEquals(2, Regex("""s\.cleared && !s\.busy\) ClearedLine\(\)""").findAll(ui("Encryption.kt")).count())
    }

    @Test
    fun theOwnSheetsBarsAndHeadingsHaveWords() {
        for (file in listOf("StatusSheet.kt", "CredentialSheet.kt", "Encryption.kt", "ProfileScreen.kt")) {
            assertFalse(file, ui(file).contains("LinearProgressIndicator("))
            assertTrue(file, ui(file).contains("LoadingBar("))
        }
        assertTrue(ui("NoticesScreen.kt").contains("LoadingRing("))
        assertTrue(ui("NoticesScreen.kt").contains(".keyScroll(list, ringGap = 0.dp) { list.layoutInfo.viewportSize.height }) {\n                    Selectable {"))
        val enc = ui("Encryption.kt")
        assertTrue(enc.contains("str(R.string.e2e_account_state_loading))"))
        assertTrue(function(enc, "fun LeaveDialog(").contains(Regex("""LeaveStep\.ASKING -> AlertDialog\([\s\S]*?DialogText \{\s+Text\(str\(R\.string\.mobile_details_busy\)\)\s+LoadingBar\(Modifier\.clearAndSetSemantics \{\}""")))
        for (busy in listOf("mobile_e2e_changing_password", "mobile_e2e_checking_password", "mobile_settings_saving")) {
            assertTrue(busy, enc.contains("liveRegion = LiveRegionMode.Polite }) { Progress(str(R.string.$busy)) }"))
        }
        assertTrue(function(enc, "private fun UnlockSheet(").contains("if (s.waiting) Text(str(R.string.e2e_account_state_loading)"))
        assertTrue(function(enc, "fun EncryptedBodyView(").contains(".semantics(mergeDescendants = true) { heading() }"))
        val profile = ui("ProfileScreen.kt")
        assertEquals(2, Regex("""semantics\(mergeDescendants = true\) \{ heading\(\) \}""").findAll(profile).count())
        // At a large font in a low window its title scrolls with the sentence, which had no room under it.
        assertTrue(profile.contains("title = if (scrolls) null else ({ Text(str(R.string.admin_unsaved_title)) }),"))
        assertTrue(profile.contains(Regex("""DialogText \{\s+if \(scrolls\) Text\(str\(R\.string\.admin_unsaved_title\), [^\n]+\s+Text\(str\(R\.string\.mobile_profile_unsaved\)\)""")))
        assertFalse(profile.contains("contentDescription = avatarLabel"))
    }

    @Test
    fun aRowThatGoesTakesItsButtonsWithIt() {
        // Without its key the next upload's Discard would stand under the focus: a second Enter would discard it too.
        val strip = function(ui("SendFiles.kt"), "fun UploadsStrip(")
        assertTrue(strip.contains("for (line in lines) key(line.id) {\n                    UploadLineView("))
        assertTrue(strip.contains("Modifier.focusGoesOn(lines.map { it.id to (it.failed != null) }, lost = onLeft)"))
        assertTrue(ui("RoomScreen.kt").contains("for (q in state.quotes) key(q.id) { QuoteBar(q)"))
        assertTrue(function(ui("SendFiles.kt"), "fun SendFilesSheet(").contains("Modifier.focusGoesOn(state.items.map { it.key }, field = messageStop) { message.requestFocus() }"))
        // At once: on the sheet's handle a second Enter closes it with all its files.
        val files = function(ui("SendFiles.kt"), "fun SendFilesSheet(")
        assertTrue(files.contains(Regex("""sheet\.remove\(key\)\s+if \(fieldKeys\(\)\) \{\s+message\.requestFocus\(\)\s+scope\.launch \{ messageStop\.takeSettled\(\) \}""")))
        assertTrue(files.contains("SheetLine(item, route, enabled = !state.sending) { remove(item.key) }"))
    }

    @Test
    fun theDateAndTimeAreMaterialsFormsForTheWindowAndTheKeyboard() {
        val picker = function(ui("StatusSheet.kt"), "private fun DateTimePicker(")
        assertTrue(picker.contains("PickerRules.low(LocalWindowLayout.current.heightDp)"))
        assertTrue(picker.contains("showModeToggle = !low,"))
        assertTrue(picker.contains("PickerRules.timeTyped(low, keyboard, scale, asked)"))
        assertTrue(picker.contains("PickerRules.timeSwitch(low, keyboard, scale)"))
        assertTrue(picker.contains("enabled = !typed || time.isInputValid,"))
        assertTrue(picker.contains("rememberSaveable(saver = PickedTime)"))
        // The sheet hangs outside of the screens: the window is given to it too, or it would read as 0 high.
        assertTrue(ui("AppShell.kt").contains("CompositionLocalProvider(LocalWindowLayout provides window) { key(entry) { StatusSheetHost("))
    }

    @Test
    fun theKeyboardGoesOnWhereItsButtonWent() {
        assertTrue(function(ui("LoginScreen.kt"), "private fun TwoFactorPanel(").contains("if (fieldKeys()) codeFocus.requestFocus()"))
        assertTrue(ui("ProfileScreen.kt").contains(".focusGoesOn(changed, field = firstStop) { if (firstField != null) first.requestFocus() }"))
        assertTrue(function(ui("RoomDetails.kt"), "private fun DetailsScreen(").contains("Modifier.focusGoesOn(actions.map(DetailsRules::rowKey))"))
        assertTrue(function(ui("StatusSheet.kt"), "private fun ClearChips(").contains("if (input.inputMode == InputMode.Keyboard) custom.requestFocus()"))
        // The bar's buttons do not change their place under the focus.
        assertTrue(function(ui("SendFiles.kt"), "fun SendFilesSheet(").contains("SheetRules.buttonsScroll(window.heightDp, window.keyboard || keys)"))
    }

    /** On Back, where Android and TalkBack go by themselves, a second press would close the page with what was typed. */
    @Test
    fun theFieldTakesOverAsRetryGoes() {
        val common = ui("Common.kt")
        assertTrue(common.contains("val here: Modifier = Modifier.bringIntoViewRequester(view).focusRequester(focus).readerStop(stop)"))
        val goes = function(common, "internal fun Modifier.goesAtOnce(")
        assertTrue(goes.contains("FocusGoesAtOnce(there, focused, reader = { reader(stop) }, toField = toField)"))
        assertTrue(goes.contains("return onFocusChanged { focused.now = it.hasFocus }.readerStop(stop)"))
        // In a column the button has gone by then: the reader is sent as it is pressed, before that.
        val pressed = function(common, "internal fun FieldPlace.goingButton(")
        assertTrue(pressed.contains("Modifier.goesAtOnce(there, reader = {}, stop = from) { focus.requestFocus() }"))
        assertTrue(pressed.contains("if (stop.takeAtOnce(from)) press() else scope.launch { try { take() } finally { press() } }"))
        // Each "Retry" of a search has it, made outside the list that takes the button away.
        val buttons = sources.values.flatMap { calls(it, Regex("""\bFindPartial\(""")) }
        assertEquals(3, buttons.size)
        for (b in buttons) assertTrue(b, b.contains(Regex("""line\.canRetry, (retryButton\)|partialButton\)|retry\.modifier, retry\.onClick\))""")))
        val list = function(ui("RoomListScreen.kt"), "private fun SearchRooms(")
        assertTrue(list.substringBefore("LazyColumn(").contains("val retryButton = Modifier.goesAtOnce(FindRules.retry(lines), reader = { field?.stop?.takeAtOnce(it) }) { field?.focus?.requestFocus() }"))
        val people = function(ui("NewRoom.kt"), "internal fun ColumnScope.PeoplePickerPart(")
        assertTrue(people.contains("val retry = field.goingButton(lines.any { it is PickerItem.Partial && it.canRetry }, picker::retry)"))
        assertTrue(people.contains("Modifier.fillMaxWidth().then(field.here)"))
        val form = function(ui("NewRoom.kt"), "fun NewRoomScreen(")
        assertTrue(form.contains("val retry = nameField.goingButton(failed?.canRetry == true, form::retryCheck)"))
        assertTrue(form.contains("TextButton(onClick = retry.onClick, enabled = failed.canRetry, modifier = retry.modifier)"))
        assertTrue(form.contains("Modifier.fillMaxWidth().then(nameField.here)"))
        // One bar's field at a time: the search's of the list, or the page's that picks a room.
        val shell = ui("AppShell.kt")
        assertTrue(shell.contains("LocalBarField provides barField"))
        assertTrue(function(shell, "private fun SearchBar(").contains("Modifier.fillMaxWidth().then(field.here)"))
        assertTrue(function(ui("PickRoom.kt"), "private fun PickField(").contains("Modifier.fillMaxWidth().then(field.here)"))
        assertFalse(LayoutRules.besideList(Screen.Pick(OpenPick.share("s", listOf("s"), Shared("x", emptyList())))))
    }

    @Test
    fun theFocusInATextIsSeen() {
        // Material's ring never comes to a link inside a text: every link is styled by [focusedLink] and drawn by [LinkedText].
        for ((file, code) in sources) {
            if (file.endsWith("Links.kt")) continue
            assertFalse(file, code.contains("TextLinkStyles("))
            for (link in calls(code, Regex("""LinkAnnotation\.Clickable\("""))) assertTrue("$file: $link", link.contains(Regex(""", (clicked|linkStyle)\)""")))
        }
        val row = ui("MessageRow.kt")
        assertEquals(4, Regex("""LinkedText\(""").findAll(function(row, "private fun BlockKindContent(")).count())
        // The field's list has no focus of its own: its choice is the only ring.
        assertTrue(ui("Suggestions.kt").contains(Regex("""\.focusProperties \{ canFocus = false \}\s+\.clickable\(enabled = enabled, role = Role\.Button, onClick = onClick\)""")))
        for ((file, code) in sources) if (!file.endsWith("Common.kt")) assertFalse(file, code.contains("SelectionContainer"))
    }

    @Test
    fun theKeyboardComesBackToThePictureItOpened() {
        val back = function(ui("Common.kt"), "fun Modifier.readerBackFrom(")
        assertTrue(back.contains("if (input.inputMode == InputMode.Keyboard)"))
        assertTrue(back.contains("focusRequester(focus).readerStop(stop)"))
        assertTrue(back.contains("last.takeFirst(url, card)"))
        assertTrue(back.contains("if (began) stop.takeSettled() else stop.take()"))
        val messages = function(ui("RoomScreen.kt"), "private fun Messages(")
        assertTrue(messages.contains("stand.key == currentView.oldestLoaded && LoadMoreRules.upAsks(currentView.snapshot, stalled)"))
        assertTrue(messages.contains("if (input.inputMode == InputMode.Keyboard) before.goOn(focus, FocusDirection.Next)"))
        assertTrue(messages.contains(".onMoveKey(session::cancelJump)"))
        // Both ends of a jump: the first unread row, and the oldest where there is none.
        assertTrue(messages.contains("landed.requestFocus()") && messages.contains("if (follows) land(target.id)"))
        assertTrue(messages.contains("if (follows) currentView.oldest?.let { land(it) }"))
        val room = function(ui("RoomScreen.kt"), "private fun Room(")
        assertTrue(room.contains("if (fieldKeys()) composerFocus.toList()"))
    }

    /** A screen reader puts the app into the keyboard's input mode: a field given the focus then would open the soft keyboard. */
    @Test
    fun noFieldTakesTheFocusUnaskedUnderAScreenReader() {
        val room = ui("RoomScreen.kt")
        assertTrue(room.contains("fun take(): Boolean = shown && keys() && field.requestFocus()"))
        assertTrue(function(room, "private fun Room(").contains("val fieldKeys = rememberFieldKeys()\n    val composerStop = rememberReaderStop()\n    val scope = rememberCoroutineScope()\n    val composerFocus = remember(session, composerStop) { ComposerFocus(fieldKeys, composerStop, scope) }"))
        // Material's typed time puts the focus in its field by itself.
        assertTrue(function(ui("StatusSheet.kt"), "private fun KeyboardSeen(").contains("if (fieldKeys()) onSeen()"))
        assertTrue(function(ui("SendFiles.kt"), "fun SendFilesSheet(").contains(".focusRequester(message).readerStop(messageStop)"))
        // The sheet is a window of its own, where the stop is looked for.
        assertTrue(function(ui("SendFiles.kt"), "fun SendFilesSheet(").substringAfter("AppSheet(").contains("val messageStop = rememberReaderStop()"))
        assertTrue(ui("ProfileScreen.kt").contains("Modifier.focusRequester(first).readerStop(firstStop)"))
    }

    /** A file with a sheet is looked at before it is added here: the sheet has a heading or a `paneTitle`. */
    @Test
    fun theSheetsAreNamed() {
        val sheet = Regex("""(?<!fun )\bAppSheet\(""")
        val named = setOf(
            "Admin.kt", "Calls.kt", "CredentialSheet.kt", "DeleteAccountSheet.kt", "Encryption.kt", "MessageActions.kt", "NewRoom.kt", "People.kt",
            "PrefsSheet.kt", "ReportSheet.kt", "RoomDetails.kt", "SendFiles.kt", "StatusSheet.kt",
        )
        assertEquals(named, sources.filterValues { sheet.containsMatchIn(it) }.keys)
        for ((file, title) in listOf("Calls.kt" to "videoconf_start_title", "DeleteAccountSheet.kt" to "legal_delete_title")) {
            assertTrue(file, ui(file).contains("Text(str(R.string.$title), style = MaterialTheme.typography.titleMedium, modifier = Modifier.semantics { heading() })"))
        }
    }

    /** Material's sheet stands in [AppSheet] alone, whose height does not change with its place: no other sheet of the app goes without it. */
    @Test
    fun everySheetIsTheAppsOwn() {
        for ((file, code) in sources) {
            val own = Regex("""\b(ModalBottomSheet|BottomSheetScaffold|BottomSheet|ModalBottomSheetDialog)\(""").findAll(code).count()
            assertEquals(file, if (file == "Sheets.kt") 1 else 0, own)
        }
        val sheet = function(ui("Sheets.kt"), "fun AppSheet(")
        assertTrue(sheet.contains("contentWindowInsets = { BottomSheetDefaults.modalWindowInsets },"))
        assertTrue(sheet.contains("Column(Modifier.steadyHeight(sheetState, BottomSheetDefaults.modalWindowInsets).watchHeld(inside)) {"))
        assertTrue(sheet.contains("dragHandle = { BottomSheetDefaults.DragHandle(Modifier.watchHeld(handle)) },"))
        assertTrue(sheet.contains("derivedStateOf { handle.value || inside.value }"))
        assertTrue(sheet.contains("CompositionLocalProvider(LocalSheetHeld provides held) { content() }"))
        assertTrue(function(ui("Sheets.kt"), "private fun Modifier.steadyHeight(").contains("SheetRules.fills("))
    }

    /** Every sheet stands centred with its content; the ones that may refuse to close do not shrink under the back gesture. */
    @Test
    fun theSheetsKeepTheirPlaceAndTheirSize() {
        val sheet = Regex("""(?<!fun )\bAppSheet\(""")
        for ((file, code) in sources.filterValues { sheet.containsMatchIn(it) }) {
            val sheets = sheet.findAll(code).map { it.range.first }.toList()
            for ((i, at) in sheets.withIndex()) assertTrue("$file, sheet $i", code.substring(at, sheets.getOrElse(i + 1) { code.length }).contains(".sheetSides()"))
            // It would keep the bar's width free also where the sheet is clear of the bar.
            assertFalse(file, code.contains("navigationBarsPadding()"))
            assertEquals(file, code.contains("confirmValueChange = "), code.contains("SheetStays("))
        }
        assertTrue(ui("ReportSheet.kt").contains("SheetStays(sheet, !ReportRules.closesByGesture(state), onBack = model::dismiss)"))
        assertTrue(ui("SendFiles.kt").contains("SheetStays(sheetState, !state.closesByGesture, onBack = sheet::dismiss)"))
        assertTrue(ui("Calls.kt").contains("SheetStays(sheet, !CallRules.canLeave(state), onBack = model::dismiss)"))
    }

    /** Refused on its way down, each of them comes back, and Back does what its owner says. */
    @Test
    fun aSheetThatStaysIsKeptOnTheScreen() {
        val stays = function(ui("Sheets.kt"), "fun SheetStays(")
        assertTrue(stays.contains("val held by LocalSheetHeld.current"))
        assertTrue(stays.contains("val now by rememberUpdatedState(stays)"))
        assertTrue(stays.contains("LaunchedEffect(sheet) { sheet.keepShown({ held }) { now } }"))
        // Seen on a device only: without the keyboard's part a Back meant for it closed the sheet with its text.
        assertTrue(stays.contains("BackHandler(enabled = stays || WindowInsets.isImeVisible, onBack = onBack)"))
        assertTrue(ui("Calls.kt").contains("confirmValueChange = { it != SheetValue.Hidden || CallRules.canLeave(model.sheet.value) },"))
    }

    /** What a screen saves in a `Scaffold` goes by the frame's place, which must not depend on what stands above it. */
    @Test
    fun theFrameHasAPlaceOfItsOwn() {
        assertTrue(function(ui("AppShell.kt"), "private fun Shell(").contains("key(\"frame\") { CompositionLocalProvider(LocalWindowLayout provides window) {"))
    }

    /** In the screens that came beside these rules: the calls, the deletion, the terms, the report. */
    @Test
    fun whatRunsThereKeepsItsButtonAndIsSaidOnce() {
        for (file in listOf("Calls.kt", "DeleteAccountSheet.kt", "TermsScreen.kt", "ReportSheet.kt")) {
            val code = ui(file)
            for (call in calls(code, Regex("""\bCircularProgressIndicator\("""))) assertTrue("$file: $call", call.contains("clearAndSetSemantics {}"))
            assertFalse(file, code.contains("LinearProgressIndicator("))
            // What runs is one live node, and so is a text of several parts.
            for (call in calls(code, Regex("""\bProgress\("""))) assertTrue("$file: $call", call.contains("live = "))
            for (call in calls(code, Regex("""\b(Box|Column|Row)\("""))) {
                if (call.contains("liveRegion")) assertTrue("$file: $call", call.contains("semantics(mergeDescendants = true) { liveRegion"))
            }
            // Only a Cancel is off while something runs; a button that started it is not.
            for (call in calls(code, Regex("""\b(Text|Outlined|Submit)?Button\("""))) {
                val enabled = Regex("""\benabled = ([^,\n]+(?:\([^)]*\))?)""").find(call)?.groupValues?.get(1) ?: continue
                val fine = enabled.startsWith("SubmitRules.enabled(") || call.startsWith("SubmitButton(") ||
                    call.startsWith("TextButton(") && call.contains(Regex("""onClick = (onClick|model::dismiss),"""))
                assertTrue("$file: $call", fine)
            }
        }
        // The ring merges itself and would be a stop inside the line.
        assertTrue(function(ui("Common.kt"), "fun Progress(").contains("CircularProgressIndicator(modifier = Modifier.clearAndSetSemantics {}.size("))
        assertEquals(1, calls(ui("TermsScreen.kt"), Regex("""\bSubmitButton\(""")).size)
        assertTrue(ui("TermsScreen.kt").contains("Column(Modifier.keyScroll(scroll) { scroll.viewportSize }"))
        assertTrue(ui("ReportSheet.kt").contains("FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End)"))
    }

    @Test
    fun theDeletionsSheetKeepsTheKeyboardAndSaysItsWarningWhole() {
        val code = ui("DeleteAccountSheet.kt")
        val sheet = function(code, "fun DeleteAccountSheet(")
        // To the texts or "Cancel", never to "Delete anyway".
        assertTrue(sheet.contains(".focusGoesOn(listOf(off, warned, screen.profile == null, screen.readFailure == null, s.confirm), field = fieldStop.takeUnless { off || warned }) {"))
        // It goes with its tap: nothing about it is busy.
        assertTrue(sheet.contains("TextButton(onClick = entry.profile::retryRead, modifier"))
        assertTrue(sheet.contains(Regex("""off -> cancel\.requestFocus\(\)\s+!warned -> field\.requestFocus\(\)\s+scroll\.maxValue > 0 -> texts\.requestFocus\(\)\s+else -> cancel\.requestFocus\(\)""")))
        assertTrue(sheet.contains("Column(Modifier.focusRequester(texts).keyScroll(scroll) { scroll.viewportSize }"))
        assertTrue(function(code, "private fun OwnerWarning(").contains("semantics(mergeDescendants = true) { liveRegion = LiveRegionMode.Polite }"))
        assertTrue(sheet.contains("if (rooms == null && s.cleared && !s.sending) ClearedLine()"))
        val button = function(code, "private fun DeleteButton(")
        assertTrue(button.contains("onClick = { if (SubmitRules.takesTap(busy, enabled)) onClick() },\n        enabled = SubmitRules.enabled(busy, enabled),"))
        assertTrue(button.contains(".focusGoesOn(SubmitRules.enabled(busy, enabled), field = field, lost = lost)"))
        // Into the field only where that opens no soft keyboard.
        assertTrue(sheet.contains("canSubmit, field = if (s.error != null) errorStop else fieldStop, lost = { field.requestFocus() })"))
        // Inside the field a live line is silent: its error is read with it.
        val field = function(code, "private fun ConfirmField(")
        assertFalse(field.contains("liveRegion"))
        assertTrue(field.contains("error?.let { { FieldErrorLine(it, s.error, errorStop) } }"))
        assertTrue(field.contains("Modifier.fillMaxWidth().focusRequester(focus).readerStop(stop).fieldError(error, answer = true)"))
        // The closed sheet's line comes into view with its button, once the screen came to rest, and once for each deletion.
        val part = function(ui("ProfileScreen.kt"), "private fun DeletePart(")
        assertTrue(part.contains("val shown = running && !sheet"))
        assertTrue(part.contains("var bring by remember(shown) { mutableStateOf(false) }\n    LaunchedEffect(shown, front) { if (shown && front) bring = true }"))
        assertTrue(part.contains("Column(Modifier.intoViewWhen(true.takeIf { bring }, settled = true)"))
        assertTrue(part.contains("if (shown) Progress(str(R.string.mobile_delete_running), live = true)"))
        assertTrue(part.contains("onClick = { if (SubmitRules.takesTap(running, enabled)) core.openDeletion(entry.serverId) },\n                enabled = SubmitRules.enabled(running, enabled),"))
    }

    @Test
    fun aCallsCardIsOneStopAndItsButtonSaysWhichCall() {
        val code = ui("Calls.kt")
        val card = function(code, "fun CallCardView(")
        assertTrue(card.contains(".focusGoesOn(card.button, lost = toRow)"))
        assertTrue(function(code, "private fun CardHead(").contains("SpokenRules.callCard(title, second, card.faces.map { it.name })"))
        val footer = function(code, "private fun CardFooter(")
        assertTrue(footer.contains("val named = SpokenRules.menuTitle(label, which.orEmpty())"))
        assertEquals(2, Regex("""Text\(label, modifier = Modifier\.semantics \{ contentDescription = named \}\)""").findAll(footer).count())
        assertTrue(function(code, "private fun Faces(").contains("modifier.clearAndSetSemantics {}"))
        val row = ui("MessageRow.kt")
        assertTrue(row.contains("val which = SpokenRules.rowLabel(authorName(row), formats.time(row.tsMs), grouped = true, nameStop = false)"))
        // The menu key works on the button too, as inside any other row.
        assertTrue(row.contains("toRow, core.clock, Modifier.menuKey(openMenu))"))
        assertTrue(function(row, "private fun Modifier.menuKey(").contains("keys.up(MenuKey.MENU, own = false).also { if (it) openMenu() }"))
        val body = function(code, "private fun CallSheetBody(")
        // Not at the opening; each step a line of its own.
        assertTrue(body.contains("key(it) { Progress(tr(it), live = busy || retried) }"))
        assertTrue(body.contains(".focusGoesOn(shown.buttons) { leave.requestFocus() }"))
        assertEquals(2, Regex("""height\.focusRequester\(leave\)""").findAll(body).count())
        assertTrue(function(code, "private fun CallSwitch(").contains(".toggleable(value = on, enabled = enabled, role = Role.Switch, onValueChange = onChange)"))
        assertTrue(function(code, "fun CallSheetHost(").contains("Column(Modifier.keyScroll(scroll) { scroll.viewportSize }"))
    }

    @Test
    fun aStatusSaysItsWordsAndWhereAWriteFailed() {
        val sheet = ui("StatusSheet.kt")
        val body = function(sheet, "private fun SheetBody(")
        for (part in StatusPart.entries) assertEquals("$part", 1, Regex("""StatusPart\.$part\b""").findAll(body).count())
        assertTrue(function(sheet, "private fun Said(").contains("Modifier.intoViewWhen(said).semantics { liveRegion = LiveRegionMode.Polite }"))
        val row = function(sheet, "private fun PlainRow(")
        assertTrue(row.contains("Column(Modifier.weight(1f)) {"))
        assertTrue(row.contains("if (dot != null) Text(tr(StatusRules.labelKey(dot))"))
        assertTrue(sheet.contains("Text(str(R.string.later_custom_set), modifier = Modifier.clearAndSetSemantics { contentDescription = set })"))
        // The sheet has closed by the time the text is told: listened to before the return.
        val host = function(sheet, "fun StatusSheetHost(")
        assertTrue(host.indexOf("model.textSet.collect") in 0 until host.indexOf("if (!state.open) return"))
        // The e-mailed code's line: said when the code was sent, never what it said before.
        assertTrue(function(ui("CredentialSheet.kt"), "private fun Proof(").contains("key(sent) { Quiet(tr(it), live = sent) }"))
    }

    @Test
    fun theViewersPictureCanBeZoomedWithoutAGesture() {
        // One node for the thumbnail and the original: it keeps the focus.
        assertEquals(1, calls(ui("ViewerScreen.kt"), Regex("""\bZoomable\(""")).size)
        assertTrue(ui("ViewerScreen.kt").contains("Zoomable(picture ?: NoPicture, media, place, turn, stay = { turner?.stay() }, onTap = { bar = !bar })"))
        // Nor a new one for the next picture.
        assertTrue(ui("AppShell.kt").contains("is Screen.Viewer -> ViewerScreen(core, screen, padding)"))
        val zoomable = function(ui("ViewerScreen.kt"), "private fun Zoomable(")
        assertTrue(zoomable.contains("stateDescription = times"))
        // Not a recomposition for each frame of a pinch.
        assertTrue(zoomable.contains("derivedStateOf { ZoomRules.times(zoom.scale) }"))
        assertTrue(zoomable.contains(") + sides.mapNotNull { (side, label) ->"))
        assertTrue(zoomable.contains("change(ZoomRules.key(zoom, key, fitW, fitH, boxW, boxH) ?: return@onKeyEvent false)"))
        assertTrue(zoomable.contains("if (e.nativeKeyEvent.repeatCount == 0) onTap()"))
        // The other pictures without a swipe, named; only those there are.
        assertTrue(zoomable.contains("Turn.OLDER to str(R.string.room_timeline_image_previous),"))
        assertTrue(zoomable.contains("Turn.NEWER to str(R.string.room_timeline_image_next),"))
        assertTrue(zoomable.contains("} + turns.filter { (way, _) -> place.can(way) }.map { (way, label) ->"))
        assertTrue(zoomable.contains("val way = SwipeRules.key(key, zoom.zoomed && painter !== NoPicture)"))
        // Seen on black, and not scaled with the picture.
        val at = listOf(".onKeyEvent {", ".onFocusChanged {", ".border(2.dp, if (focused) Color.White else Color.Transparent)", ".focusable()", ".graphicsLayer {").map(zoomable::indexOf)
        assertTrue("$at", at.all { it >= 0 } && at == at.sorted())
    }

    @Test
    fun theViewerAndThePlayerSayWhatHappens() {
        val viewer = ui("ViewerScreen.kt")
        val video = ui("VideoScreen.kt")
        assertTrue(function(viewer, "internal fun OnBlack(").contains("liveRegion = LiveRegionMode.Polite"))
        assertEquals(5, calls(viewer, Regex("""\bOnBlack\(""")).size)
        assertEquals(3, calls(video, Regex("""\bOnBlack\(""")).size)
        assertTrue(video.contains("video.contentDescription = media.name ?: "))
        // "Download" and "Cancel download" are one button, and stopping is said.
        assertEquals(1, Regex("""if \(running != null\) R\.string\.mobile_files_cancel_download else R\.string\.room_render_download""").findAll(video).count())
        assertEquals(1, Regex("""mobile_files_cancel_download""").findAll(video).count())
        assertTrue(video.contains(Regex("""if \(running != null\) \{\s+say\(stopped\)\s+core\.downloads""")))
        assertTrue(viewer.contains("str(R.string.mobile_viewer_loading)"))
        assertTrue(viewer.contains(".then(if (worded) Modifier.background(Color.Black.copy(alpha = 0.6f), RoundedCornerShape(8.dp)).padding(12.dp) else Modifier)"))
        val bar = function(viewer, "internal fun MediaBar(")
        assertTrue(bar.contains("modifier = Modifier.weight(1f).semantics { heading() },"))
        assertTrue(bar.contains("maxLines = 2,"))
        assertTrue(bar.contains("if (playing) R.string.mobile_viewer_pause else R.string.mobile_viewer_play"))
        // Animations off in the system: a moving picture starts only at a tap.
        assertTrue(viewer.contains("decoder?.player(plays = ValueAnimator.areAnimatorsEnabled())"))
        assertTrue(viewer.contains("playing = playing,"))
        val files = ui("Files.kt")
        assertTrue(files.contains("core.background { keep(ref != null, file?.path?.let(::File), target, ref?.name)?.let(core::post) }"))
        assertTrue(files.contains("text = { DialogText { Text(str(R.string.mobile_files_no_app)) } },"))
    }
}
