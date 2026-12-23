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
        // The composer, the files' caption, the report, a new room's topic, a room's texts, the bio.
        assertEquals(6, several)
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
        assertEquals(9, hinted)
        // The composer says that a message is being edited.
        assertTrue(ui("RoomScreen.kt").contains(".fieldHint(value.text, str(if (editing != null) R.string.room_composer_editing else R.string.room_composer_placeholder))"))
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
        assertTrue(ui("Settings.kt").contains("SubmitButton(\n            label = str(R.string.room_panel_save),"))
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
        assertEquals("Modifier.semantics(mergeDescendants = true) { label?.let { contentDescription = it } }.then(keys)", stop.substringBefore("} else {").trim())
        assertEquals("Modifier\n            }", stop.substringAfter("} else {").trim())
        assertTrue(line.contains("modifier = longPress\n                    .then(stop)"))
        assertTrue(line.contains("longPress.semantics(mergeDescendants = true) {}.then(keys))"))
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
        assertTrue(block.contains("Modifier.semantics(mergeDescendants = true) {}.clearAndSetSemantics {\n            contentDescription = said\n            role = Role.Button\n            onClick {\n                show()"))
        assertTrue(block.contains("Box(modifier = reveal) {"))
        // Nor is it said after a jump, or when a collapsed row is shown.
        val line = function(ui("MessageRow.kt"), "fun MessageLine(")
        assertTrue(line.contains("model.attachments, spoiler.takeUnless { revealed }, formats.stamp, resolver::resolve,"))
        assertTrue(line.contains(Regex("""session\.takeAnnouncement\(row\.id\)\) \{[\s\S]{0,300}?say\(spoken\(instead\)\)""")))
        assertEquals(1, sources.values.sumOf { Regex("""\bshownRow\(""").findAll(it).count() })
        assertEquals(2, Regex("""\bspoken\(""").findAll(line).count())
    }

    @Test
    fun whatAMessageIsMadeOfHasWords() {
        val rows = ui("MessageRow.kt")
        assertTrue(function(rows, "fun DaySeparator(").contains("semantics { heading() }"))
        assertTrue(function(rows, "fun UnreadDivider(").contains("semantics { heading() }"))
        assertEquals(2, Regex("""heading\(\)""").findAll(rows).count())
        assertTrue(function(rows, "private fun RichBlockLine(").contains("if (level == 0) Modifier.semantics { contentDescription = quote } else Modifier"))
        assertTrue(function(rows, "private fun BlockKindContent(").contains("modifier = Modifier.clearAndSetSemantics { contentDescription = mark })"))
        assertTrue(function(rows, "private fun BlockKindContent(").contains("Modifier.keyScroll(scroll, Orientation.Horizontal) { scroll.viewportSize }.horizontalScroll(scroll)"))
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
        assertTrue(card.contains(Regex("""if \(tapLabel != null\) \{\s+Modifier\.combinedClickable\([^{}]+\} else \{\s+Modifier\s+\}""")))
        assertEquals(1, Regex("""combinedClickable\(""").findAll(card).count())
        assertFalse(card.contains("enabled = "))
        assertTrue(card.contains("SayFailure(core.failureVoices, ref, failure?.let { tr(it) }, actor.tries.value + plays)"))
        // The button that was pressed stays while the sound downloads.
        assertTrue(card.contains(Regex("""when \{\s+f\.kind == FileKind\.AUDIO -> PlayButton\(sound\?\.phase, state as\? DownloadState\.Running, tapLabel, onTap\)\s+state is DownloadState\.Running -> DownloadRing\(""")))
        val voice = function(ui("FileCards.kt"), "internal fun SayFailure(")
        assertTrue(voice.contains("if (watch.next(failure != null) && voices.take(ref, watch)) failure?.let(say)"))
        assertTrue(voice.contains("if (watch.tried(tries)) {\n            voices.tried(ref, watch)"))
        assertTrue(voice.contains("onDispose { voices.gone(ref, watch) }"))
        val button = function(ui("FileCards.kt"), "private fun PlayButton(")
        assertTrue(button.contains(Regex("""if \(label == null\) \{\s+Icon\([^\n]+\s+return""")))
        assertFalse(button.contains("enabled = "))
        assertEquals(1, Regex("""\bIconButton\(""").findAll(button).count())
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
        assertTrue(failed.contains("session.retrySend(row.id)\n                    say(sending)\n                    toRow()"))
        assertTrue(failed.contains("if (input.inputMode == InputMode.Keyboard && !toField()) focus.moveFocus(FocusDirection.Next)\n                    session.discard(row.id)\n                    say(discarded)"))
        val line = function(ui("MessageRow.kt"), "fun MessageLine(")
        assertTrue(line.contains(Regex("""onShow\(\)\s+say\(spoken\(null\)\)""")))
        assertEquals(2, Regex("""Failed\(session, row, toRow, toField\)""").findAll(line).count())
        assertTrue(ui("RoomScreen.kt").contains("toField = composerFocus::take,"))
        // A spoiler, in the text and in what is attached: what it hid.
        assertTrue(line.contains(Regex("""val reveal = \{ text: String ->\s+revealed = true\s+say\(text\)\s+toRow\(\)\s+\}""")))
        assertEquals(1, Regex("""revealed = true""").findAll(line).count())
        assertTrue(line.contains("Body(row, model.body, revealed, reveal, formats"))
        assertTrue(line.contains(Regex("""formats,\s+revealed,\s+reveal,\s+openLink""")))
        assertTrue(function(ui("MessageRow.kt"), "private fun BlockContent(").contains("val show = { onReveal(RichRules.spokenShown(block.runs, formatTime)) }"))
        val actions = ui("MessageActions.kt")
        assertTrue(function(actions, "fun MessageActionsLayer(").contains("SpokenRules.ownReaction(g.emoji, it.reactions)"))
        // Only one that is given, not one taken back.
        assertTrue(actions.contains("if (it.givenKey == null) onGiven("))
        assertTrue(actions.contains("if (!given) onGiven("))
    }

    @Test
    fun theMessagesSheetsAreNamedReadToTheEndAndReachedByTab() {
        val actions = ui("MessageActions.kt")
        assertTrue(function(actions, "private fun MenuSheet(").contains("val named = if (menu.entries != null) Modifier.semantics { paneTitle = title } else Modifier"))
        assertTrue(function(actions, "private fun PickerSheet(").contains("rememberSheetState(skipPartiallyExpanded = rememberWholeSheet())"))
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
            Triple(files, "FILES_HEAD", listOf("item(key = FilesHead.SEARCH) { FilesSearch(m) }", "item(key = FilesHead.KINDS)")),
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
        assertTrue(form.contains("if (refused != null) error(refused)"))
        assertTrue(form.contains("supportingText = refused?.let { l -> { Text(l) } },"))
        val above = form.indexOf("SettingsRules.aboveSave(state)?.let { l ->\n            if (l.error) {\n                ErrorLine(tr(l.text))")
        assertTrue(above > form.indexOf("form::hideSystemMessages") && above < form.indexOf("SubmitButton("))
        val new = function(ui("NewRoom.kt"), "fun NewRoomScreen(")
        assertTrue(new.contains("val refused = nameLine?.takeIf { FormRules.nameBad(state.nameState) }"))
        assertTrue(new.contains("semantics { if (refused != null) error(refused) }"))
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
        // The search of every room has its own live line.
        assertFalse(ui("SearchAll.kt").contains("OutcomeSay("))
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
        // One live sentence; the countdown is not.
        assertEquals(1, Regex("liveRegion").findAll(report).count())
        assertTrue(report.contains(Regex("""tr\(InviteRules\.summary\(r\)\),\s+style = [^\n]+\s+modifier = Modifier\.intoViewWhen\(r\.takeUnless \{ busy \}\)\.semantics \{ liveRegion""")))
        assertTrue(function(ui("Admin.kt"), "fun AddPeopleScreen(").contains("Box(Modifier.intoViewWhen(e)) { ErrorLine(tr(e)) }"))
        assertTrue(function(ui("Common.kt"), "fun Modifier.intoViewWhen(").contains("if (key == null) return@LaunchedEffect\n        if (settled) delay(SETTLE_MS)\n        requester.bringIntoView()"))
        val sheet = function(ui("RoomDetails.kt"), "fun RoomSheetHost(")
        assertTrue(sheet.contains("Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).navigationBarsPadding()"))
        assertTrue(sheet.contains("Modifier.intoViewWhen(f).padding("))
    }

    @Test
    fun whatRunsKeepsTheFocus() {
        // A disabled field, row or button loses the keyboard's place.
        val busyFields = mapOf(
            "NewRoom.kt" to listOf("readOnly = state.busy,", "readOnly = state.busy,", "readOnly = !enabled,"),
            "Find.kt" to listOf("readOnly = bar.busy,"),
            "ReportSheet.kt" to listOf("readOnly = state.busy,"),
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
        assertTrue(function(ui("NewRoom.kt"), "internal fun NewSheet(").contains("semantics { paneTitle = title }"))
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
    }

    @Test
    fun theKeyboardSendsAndPicks() {
        val composer = function(ui("RoomScreen.kt"), "private fun ComposerArea(")
        // A chosen suggestion first, then sending, then Tab's own meaning.
        val order = listOf(".suggestKeys(suggestions, chosen, pick)", ".ctrlEnter(submit)", ".tabLeaves()").map { composer.indexOf(it) }
        assertTrue("$order", order.first() >= 0 && order == order.sorted())
        assertTrue(composer.contains("val submit = { if (editing == null) session.send(composer, send) else session.actions.save() }"))
        assertTrue(composer.contains("val chosen = remember(suggestions?.items) { ChosenSuggestion() }"))
        // So does what the bars' buttons do.
        assertTrue(composer.contains(".focusGoesOn(editing?.id to state.quotes.map { it.id }) { composerFocus.take() }"))
        assertEquals(3, Regex("""UploadsStrip\(session, header, uploadsMax\) \{ composerFocus\.take\(\) \}""").findAll(composer).count())
        assertTrue(function(ui("RoomScreen.kt"), "private fun Room(").contains(Regex("""Box\(Modifier\.focusGoesOn\(\(bar != null\) to \(bar\?\.canJump == true\)\) \{ if \(visible\) composerFocus\.take\(\) \}\) \{\s+bar\?\.let""")))
        val goes = function(ui("Common.kt"), "fun Modifier.focusGoesOn(")
        assertTrue(goes.contains("val had = inside\n    LaunchedEffect(content) {\n        if (!had || input.inputMode != InputMode.Keyboard) return@LaunchedEffect\n        withFrameNanos {}\n        if (!inside) goOn()"))
        // What the button does takes it away: the focus goes to the field.
        assertTrue(composer.contains("LaunchedEffect(editing == null, state.canSend || editing != null) { if (hadButton) composerFocus.take() }"))
        assertTrue(composer.contains("Box(Modifier.onFocusChanged { onButton = it.hasFocus }) {"))
        val save = function(ui("RoomScreen.kt"), "private fun SaveButton(")
        assertTrue(save.contains("onClick = { if (SubmitRules.takesTap(saving, enabled)) onSave() },\n        enabled = SubmitRules.enabled(saving, enabled),"))
        assertTrue(save.contains("if (saving) stateDescription = busy"))
        assertEquals(1, Regex("""\bIconButton\(""").findAll(save).count())
        val send = function(ui("Common.kt"), "fun Modifier.ctrlEnter(")
        assertTrue(send.contains("Modifier = onPreviewKeyEvent { e ->"))
        assertTrue(send.contains("if (!FocusKeys.sends(e.isCtrlPressed, e.isShiftPressed, e.isAltPressed, e.isMetaPressed)) return@onPreviewKeyEvent false"))
        assertTrue(send.contains("e.type == KeyEventType.KeyDown && e.nativeKeyEvent.repeatCount == 0"))
        assertTrue(function(ui("SendFiles.kt"), "fun SendFilesSheet(").contains(".ctrlEnter(sheet::send).tabLeaves()"))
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
            "Column(Modifier.weight(1f, fill = false).verticalScroll(rememberScrollState())) {", "mobile_send_files_title", "FileRoute.sheetRefusal(route)",
            "key(item.key) { SheetLine(", "state.textProblem?.let", "TextField(", "if (buttonsScroll) SheetButtons(state, sheet)\n            }\n            if (!buttonsScroll) SheetButtons(state, sheet)",
        ).map { sheet.indexOf(it) }
        assertTrue("$order", order.first() >= 0 && order == order.sorted())
        assertFalse(files.contains("LazyColumn("))
        val buttons = function(files, "private fun SheetButtons(")
        assertTrue(buttons.contains("onClick = { if (SubmitRules.takesTap(state.sending, state.canSend)) sheet.send() },\n            enabled = SubmitRules.enabled(state.sending, state.canSend),"))
        assertTrue(function(files, "fun AttachSheet(").contains("Modifier.semantics { paneTitle = title }"))
        val line = function(files, "private fun UploadLineView(")
        assertTrue(line.contains("ErrorLine(reason, spoken = SpokenRules.about(line.name, reason))"))
        assertTrue(line.contains(Regex("""if \(under\) \{\s+FlowRow\([^\n]+\{ FailedUploadButtons\(""")))
        assertTrue(line.contains("if (!under) FailedUploadButtons(line, busy, session)"))
        val two = files.substring(files.indexOf("private fun FailedUploadButtons("))
        // While its call runs a button stays on; its row's change hands the focus on.
        assertFalse((line + two).contains("enabled = "))
        for (call in listOf("cancelUpload", "retryUpload", "discardUpload")) assertTrue(call, (line + two).contains("if (!busy) session.$call(line.id) }"))
        assertTrue(function(files, "fun UploadsStrip(").contains("Box(Modifier.focusGoesOn(lines.map { it.id to (it.failed != null) }, onLeft)) {\n        if (lines.isEmpty()) return@Box"))
        assertTrue(two.contains("Text(str(R.string.room_timeline_retry), modifier = Modifier.semantics { contentDescription = retry })"))
        assertTrue(two.contains("Text(str(R.string.room_timeline_discard), modifier = Modifier.semantics { contentDescription = discard })"))
    }

    @Test
    fun whatHappensInARoomIsSaid() {
        val room = ui("RoomScreen.kt")
        val screen = function(room, "private fun Room(")
        assertTrue(screen.contains("SayFailedSends(session, visible)"))
        assertTrue(screen.contains("onMarkRead = onMarkRead)"))
        assertTrue(screen.contains(Regex("""if \(composer\.addQuote\(q\)\) \{\s+say\(resolver\.resolve\(text\("room_composer\.quoting", "user" to q\.author\)\)\)\s+if \(input\.inputMode == InputMode\.Keyboard\) quoted\+\+""")))
        assertTrue(screen.contains("LaunchedEffect(quoted) { if (quoted > 0) composerFocus.take() }"))
        val failed = function(room, "private fun SayFailedSends(")
        // Nothing is spoken for a stopped window: what fails meanwhile waits.
        assertTrue(failed.contains("LaunchedEffect(session, visible, say, resolver) {\n        if (!visible) return@LaunchedEffect\n"))
        assertTrue(failed.contains("combine(session.timeline.filterNotNull(), session.failures.retries) { t, _ -> t }.collect { t ->"))
        assertTrue(failed.contains("if (failed.isNotEmpty()) say(SpokenRules.notSent(failed, t.header.send, resolver::resolve))"))
        val marked = function(room, "private fun sayMarkedRead(")
        assertTrue(marked.contains("rememberUpdatedState(!bar && visible)"))
        assertTrue(marked.contains("snapshotFlow { gone }.first { it } } != null) say(done)"))
        val messages = function(room, "private fun Messages(")
        assertTrue(messages.contains(Regex("""if \(revealing\) \{\s+delay\(SAY_LOADING_MS\)\s+say\(loadingOlder\)""")))
        // Only while the room is visible; the number alone, never a name or a text.
        assertTrue(messages.contains("LaunchedEffect(memory, roomVisible, say, resolver) {\n        if (!roomVisible) return@LaunchedEffect"))
        assertTrue(messages.contains("say(resolver.resolve(ThreadRules.newBelow(memory.arrivals.take(core.clock()), session.thread != null)))"))
        assertTrue(messages.contains("reached = item.row.id == reached,"))
        assertTrue(function(ui("MessageRow.kt"), "fun MessageLine(").contains("LaunchedEffect(reached, row.id) {\n        if (reached && session.takeAnnouncement(row.id)) {"))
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
        assertTrue(shell.contains(".pane(SpokenRules.paneTitle(screen, names, placeholder = twoPanes, resolve = texts::resolve)),"))
        val pane = function(shell, "private fun Modifier.pane(")
        assertTrue(pane.contains("isTraversalGroup = true\n    if (title != null) paneTitle = title"))
        // The terms have a window of their own.
        assertTrue(function(ui("TermsScreen.kt"), "fun TermsWindow(").contains("modifier = Modifier.semantics { if (title != null) paneTitle = title },"))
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
        assertTrue(function(shell, "private fun WorkspaceMenu(").contains("role = Role.Button) { open = true }.semantics { heading() },"))
        val title = "maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.semantics { heading() })"
        assertTrue(function(shell, "private fun Switcher(").contains("Text(title, $title"))
        assertTrue(function(shell, "private fun ScreenBar(").contains("Text(screen.opening.title, $title"))
        assertTrue(function(ui("RoomScreen.kt"), "fun RoomTitle(").contains(".semantics(mergeDescendants = true) { heading() }"))
        assertTrue(ui("RoomScreen.kt").substringAfter("fun ThreadTitle(").contains("Text(info?.let { tr(it.title) } ?: \"\", $title"))
        assertTrue(function(ui("ThreadListScreen.kt"), "fun ThreadListTitle(").contains("Text(str(R.string.room_header_threads), $title"))
        assertTrue(function(ui("LoginScreen.kt"), "fun LoginScreen(").contains("style = MaterialTheme.typography.headlineSmall, modifier = Modifier.semantics { heading() })"))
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
        assertTrue(say.contains("LaunchedEffect(said, kind, sentence, delayMs, taps) {\n        delay(said.waitMs(kind, delayMs))\n        if (said.next(kind, sentence))"))
        // Kept with the account: a rotation says nothing again.
        assertTrue(say.contains("val said = entry.connectionSaid"))
        val retry = function(strip, "internal fun RetryButton(")
        assertTrue(retry.contains("core.reconnect(entry.serverId)\n            entry.connectionSaid.tapped()\n            say(connecting)"))
        // The strip's two forms and the account screen.
        assertEquals(2, calls(strip, Regex("""\bRetryButton\(""")).size)
        assertEquals(1, calls(ui("HomeScreen.kt"), Regex("""\bRetryButton\(""")).size)
        // At a large font the button goes under the sentence, whole and at the end side.
        assertTrue(strip.contains("if (line.retry && LargeFont.wraps(LocalDensity.current.fontScale)) {"))
        assertTrue(strip.contains(Regex("""FlowRow\([^\n]+\{\s+Sentence\(line\)\s+Box\(contentAlignment = Alignment\.CenterEnd, modifier = Modifier\.weight\(1f\)\) \{\s+RetryButton\(core, entry, Modifier\.width\(IntrinsicSize\.Max\)\)""")))
        assertTrue(strip.contains("maxLines = LargeFont.stripLines(LocalDensity.current.fontScale)"))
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

    @Test
    fun theKeyboardComesBackToTheRoomsRow() {
        val shell = ui("AppShell.kt")
        assertTrue(shell.contains("val lastRoom = remember { LastRoom() }\n        SideEffect { lastRoom.seen(screen, twoPanes) }"))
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
        for (start in listOf("private fun FoundLineLayout(", "private fun DirectoryLine(")) {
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
        assertTrue(ui("Common.kt").contains("fun fieldEnabled(busy: Boolean): Boolean = SubmitRules.fieldEnabled(busy, keyboard = LocalInputModeManager.current.inputMode == InputMode.Keyboard)"))
        val login = ui("LoginScreen.kt")
        // What a refusal empties turns the button off: the keyboard goes to it.
        for (f in listOf("passwordFocus", "codeFocus")) assertTrue(f, login.contains(".focusGoesOn(SubmitRules.enabled(locked, complete)) { $f.requestFocus() }"))
        assertEquals(1, Regex("""\.focusRequester\(codeFocus\)""").findAll(login).count())
        assertEquals(1, Regex("""\.focusRequester\(focus\)""").findAll(login).count())
        assertTrue(login.contains(Regex("""locked,\s+passwordFocus,""")) && login.contains("locked, codeFocus, refused,"))
        val credentials = ui("CredentialSheet.kt")
        assertTrue(credentials.contains(".focusGoesOn(SubmitRules.enabled(s.sending, canSubmit)) { proof.requestFocus() }"))
        assertTrue(credentials.contains("if (CredentialRules.showsProof(factor, s.code)) Modifier else Modifier.focusRequester(focus)"))
        assertTrue(credentials.contains("ime, onDone, focus)"))
        assertTrue(credentials.contains("val modifier = Modifier.fillMaxWidth().focusRequester(focus).semantics"))
        val unlock = function(ui("Encryption.kt"), "private fun UnlockSheet(")
        assertTrue(unlock.contains("enabled = on, modifier = each.heightIn(min = 48.dp).focusGoesOn(on) { field.requestFocus() })"))
        assertTrue(unlock.contains(Regex("""Box\(Modifier\.focusRequester\(field\)\) \{\s+PassphraseField\(""")))
        assertEquals(2, Regex("""readOnly = locked,""").findAll(login).count())
        assertTrue(function(login, "private fun SecretField(").contains("InputTransformation { if (held) revertAllChanges() }"))
        assertTrue(ui("AddServerScreen.kt").contains("readOnly = !editing,"))
        assertTrue(ui("StatusSheet.kt").contains("readOnly = state.busy != null,"))
        assertEquals(2, calls(login, Regex("""\bSubmitButton\(""")).size)
        assertEquals(2, calls(ui("AddServerScreen.kt"), Regex("""\bSubmitButton\(""")).size)
        assertEquals(1, calls(ui("CredentialSheet.kt"), Regex("""\bSubmitButton\(""")).size)
        assertTrue(ui("CredentialSheet.kt").contains("enabled = SubmitRules.enabled(s.sending, canSubmit),"))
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
            assertTrue(start, function(login, start).contains(Regex("""FormError\(error\)\n\s+SubmitButton\(""")))
        }
        assertTrue(function(login, "private fun BrowserPanel(").contains("FormError(error)"))
        assertTrue(function(login, "private fun FormError(").contains("Box(Modifier.intoViewWhen(error)) { ErrorLine(tr(error)) }"))
        assertTrue(function(login, "private fun Notice(").contains("liveRegion = LiveRegionMode.Polite"))
        assertTrue(function(login, "private fun OptionsPanel(").contains("live = retried)"))
        // The panels that take the form's place, and their titles.
        assertEquals(2, Regex("""semantics \{ paneTitle = title \}""").findAll(login).count())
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
        assertTrue(add.contains("semantics { if (error != null) error(error) }"))
        assertTrue(add.contains(Regex("""info\.siteName,\s+style = [^\n]+\s+modifier = Modifier\.semantics \{\s+heading\(\)\s+liveRegion = LiveRegionMode\.Polite""")))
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
            assertTrue(file, ui(file).contains("if (error != null) error(error)"))
            assertTrue(file, ui(file).contains("error?.let { { Text(it) } }"))
            assertTrue(file, ui(file).contains("if (s.cleared && !s."))
        }
        assertTrue(ui("ProfileScreen.kt").contains("error?.let { Text(it) }"))
        assertTrue(function(ui("Common.kt"), "fun ClearedLine(").contains("liveRegion = LiveRegionMode.Polite"))
        assertEquals(2, Regex("""s\.cleared && !s\.busy\) ClearedLine\(\)""").findAll(ui("Encryption.kt")).count())
    }

    @Test
    fun theOwnSheetsBarsAndHeadingsHaveWords() {
        for (file in listOf("StatusSheet.kt", "CredentialSheet.kt", "Encryption.kt", "ProfileScreen.kt")) {
            assertFalse(file, ui(file).contains("LinearProgressIndicator("))
            assertTrue(file, ui(file).contains("LoadingBar("))
        }
        assertTrue(ui("NoticesScreen.kt").contains("LoadingRing("))
        assertTrue(ui("NoticesScreen.kt").contains(".keyScroll(list) { list.layoutInfo.viewportSize.height }"))
        val enc = ui("Encryption.kt")
        assertTrue(enc.contains("str(R.string.e2e_account_state_loading))"))
        assertTrue(function(enc, "fun LeaveDialogs(").contains(Regex("""LeaveStep\.ASKING -> AlertDialog\([\s\S]*?DialogText \{\s+Text\(str\(R\.string\.mobile_details_busy\)\)\s+LoadingBar\(Modifier\.clearAndSetSemantics \{\}""")))
        for (busy in listOf("mobile_e2e_changing_password", "mobile_e2e_checking_password", "mobile_settings_saving")) {
            assertTrue(busy, enc.contains("liveRegion = LiveRegionMode.Polite }) { Progress(str(R.string.$busy)) }"))
        }
        assertTrue(function(enc, "private fun UnlockSheet(").contains("if (s.waiting) Text(str(R.string.e2e_account_state_loading)"))
        assertTrue(function(enc, "fun EncryptedBodyView(").contains(".semantics(mergeDescendants = true) { heading() }"))
        val profile = ui("ProfileScreen.kt")
        assertEquals(2, Regex("""semantics\(mergeDescendants = true\) \{ heading\(\) \}""").findAll(profile).count())
        assertTrue(profile.contains("text = { DialogText { Text(str(R.string.mobile_profile_unsaved)) } },"))
        assertFalse(profile.contains("contentDescription = avatarLabel"))
    }

    /** A file with a sheet is looked at before it is added here: the sheet has a heading or a `paneTitle`. */
    @Test
    fun theSheetsAreNamed() {
        val sheet = Regex("""\bModalBottomSheet\(""")
        val named = setOf(
            "Admin.kt", "Calls.kt", "CredentialSheet.kt", "DeleteAccountSheet.kt", "Encryption.kt", "MessageActions.kt", "NewRoom.kt", "People.kt",
            "PrefsSheet.kt", "ReportSheet.kt", "RoomDetails.kt", "SendFiles.kt", "StatusSheet.kt",
        )
        assertEquals(named, sources.filterValues { sheet.containsMatchIn(it) }.keys)
        for ((file, title) in listOf("Calls.kt" to "videoconf_start_title", "DeleteAccountSheet.kt" to "legal_delete_title")) {
            assertTrue(file, ui(file).contains("Text(str(R.string.$title), style = MaterialTheme.typography.titleMedium, modifier = Modifier.semantics { heading() })"))
        }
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
        assertTrue(sheet.contains(".focusGoesOn(listOf(off, warned, screen.profile == null, screen.readFailure == null, s.confirm)) {"))
        // It goes with its tap: nothing about it is busy.
        assertTrue(sheet.contains("TextButton(onClick = entry.profile::retryRead, modifier"))
        assertTrue(sheet.contains(Regex("""off -> cancel\.requestFocus\(\)\s+!warned -> field\.requestFocus\(\)\s+scroll\.maxValue > 0 -> texts\.requestFocus\(\)\s+else -> cancel\.requestFocus\(\)""")))
        assertTrue(sheet.contains("Column(Modifier.focusRequester(texts).keyScroll(scroll) { scroll.viewportSize }"))
        assertTrue(function(code, "private fun OwnerWarning(").contains("semantics(mergeDescendants = true) { liveRegion = LiveRegionMode.Polite }"))
        assertTrue(sheet.contains("if (rooms == null && s.cleared && !s.sending) ClearedLine()"))
        val button = function(code, "private fun DeleteButton(")
        assertTrue(button.contains("onClick = { if (SubmitRules.takesTap(busy, enabled)) onClick() },\n        enabled = SubmitRules.enabled(busy, enabled),"))
        assertTrue(button.contains(".focusGoesOn(SubmitRules.enabled(busy, enabled), lost)"))
        // Inside the field a live line is silent: its error is read with it.
        val field = function(code, "private fun ConfirmField(")
        assertFalse(field.contains("liveRegion"))
        assertTrue(field.contains("error?.let { { Text(it) } }"))
        assertTrue(field.contains("Modifier.fillMaxWidth().focusRequester(focus).semantics { if (error != null) error(error) }"))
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
        assertTrue(card.contains(".focusGoesOn(card.button, toRow)"))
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
        // The e-mailed code's line: said when it was asked for.
        assertTrue(function(ui("CredentialSheet.kt"), "private fun Proof(").contains("live = s.code != CodeStep.NOT_SENT"))
    }

    @Test
    fun theViewersPictureCanBeZoomedWithoutAGesture() {
        // One node for the thumbnail and the original: it keeps the focus.
        assertEquals(1, calls(ui("ViewerScreen.kt"), Regex("""\bZoomable\(""")).size)
        assertTrue(ui("ViewerScreen.kt").contains("if (picture != null) Zoomable(picture, media, onTap = { bar = !bar })"))
        val zoomable = function(ui("ViewerScreen.kt"), "private fun Zoomable(")
        assertTrue(zoomable.contains("stateDescription = times"))
        // Not a recomposition for each frame of a pinch.
        assertTrue(zoomable.contains("derivedStateOf { ZoomRules.times(zoom.scale) }"))
        assertTrue(zoomable.contains(") + sides.mapNotNull { (side, label) ->"))
        assertTrue(zoomable.contains("zoom = ZoomRules.key(zoom, key, fitW, fitH, boxW, boxH) ?: return@onKeyEvent false"))
        assertTrue(zoomable.contains("if (e.nativeKeyEvent.repeatCount == 0) onTap()"))
        // Seen on black, and not scaled with the picture.
        val at = listOf(".onKeyEvent {", ".onFocusChanged {", ".border(2.dp, if (focused) Color.White else Color.Transparent)", ".focusable()", ".graphicsLayer {").map(zoomable::indexOf)
        assertTrue("$at", at.all { it >= 0 } && at == at.sorted())
    }

    @Test
    fun theViewerAndThePlayerSayWhatHappens() {
        val viewer = ui("ViewerScreen.kt")
        val video = ui("VideoScreen.kt")
        assertTrue(function(viewer, "internal fun OnBlack(").contains("liveRegion = LiveRegionMode.Polite"))
        assertEquals(3, calls(viewer, Regex("""\bOnBlack\(""")).size)
        assertEquals(3, calls(video, Regex("""\bOnBlack\(""")).size)
        assertTrue(video.contains("video.contentDescription = media.name ?: "))
        assertTrue(viewer.contains("str(R.string.mobile_viewer_loading)"))
        assertTrue(viewer.contains(".then(if (worded) Modifier.background(Color.Black.copy(alpha = 0.6f), RoundedCornerShape(8.dp)).padding(12.dp) else Modifier)"))
        val bar = function(viewer, "internal fun MediaBar(")
        assertTrue(bar.contains("modifier = Modifier.weight(1f).semantics { heading() },"))
        assertTrue(bar.contains("maxLines = 2,"))
        assertTrue(bar.contains("if (playing) R.string.mobile_viewer_pause else R.string.mobile_viewer_play"))
        // Animations off in the system: a moving picture starts only at a tap.
        assertTrue(viewer.contains("if (ValueAnimator.areAnimatorsEnabled()) (drawable as? Animatable)?.start()"))
        assertTrue(viewer.contains("playing = moving?.playing,"))
        val files = ui("Files.kt")
        assertTrue(files.contains("SaveRules.sentence(step, after)?.let(core::post)"))
        assertTrue(files.contains("text = { DialogText { Text(str(R.string.mobile_files_no_app)) } },"))
    }
}
