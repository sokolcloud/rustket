package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.ErrorKind
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** The window rules ([LayoutRules]) over every screen kind and their boundaries, and the shell's wiring of them. */
class LayoutTest {
    private val room = OpenRoom("S", "R")
    private val media = OpenMedia(room, null, MediaKind.PICTURE, "https://chat.example.com/file-upload/x", null)

    /** One screen of every kind ([Screen] is sealed: a new kind fails [everyKindIsListed]). */
    private val all: List<Screen> = listOf(
        Screen.Starting,
        Screen.StartFailed(text("app.error")),
        Screen.AddServer(ScreenRules.FIRST_SERVER, cancellable = false),
        Screen.Restoring("S"),
        Screen.WaitingForSecrets("S"),
        Screen.Login("S"),
        Screen.Home("S"),
        Screen.Room("S", "R"),
        Screen.Opening("S", OpenTarget("S", AppTarget.Room("R"), "R", 1)),
        Screen.Directory("S"),
        Screen.SearchAll("S"),
        Screen.New("S", NewKind.DIRECT),
        Screen.ThreadList("S", "R"),
        Screen.Search("S", "R"),
        Screen.Panel("S", "R", PanelKind.DETAILS),
        Screen.Thread("S", "R", "T"),
        Screen.Account("S"),
        Screen.AppSettings("S"),
        Screen.Profile("S"),
        Screen.Notices("S"),
        Screen.Viewer(media),
        Screen.Video(media.copy(kind = MediaKind.VIDEO)),
        Screen.Failed("S", ErrorInfo(ErrorKind.Internal, "x")),
        Screen.Diagnostics,
        Screen.Terms,
        Screen.AgeClosed(AgeReason.ADULTS),
        Screen.SelectText(OpenText(room, null, "m", 1, "Bob", "text", false, emptyMap())),
        Screen.Pick(OpenPick.forward(room, null, QuoteDraft("m", "Bob", "text"))),
    )

    private val beside = setOf(Screen.Home::class, Screen.Opening::class, Screen.Room::class, Screen.Thread::class, Screen.ThreadList::class, Screen.Search::class, Screen.Panel::class)

    /** Exhaustive: a new kind of [Screen] fails to compile here until it is in [all]. */
    private fun kind(s: Screen): Int = when (s) {
        Screen.Starting -> 0
        is Screen.StartFailed -> 1
        is Screen.AddServer -> 2
        is Screen.Restoring -> 3
        is Screen.WaitingForSecrets -> 4
        is Screen.Login -> 5
        is Screen.Home -> 6
        is Screen.Room -> 7
        is Screen.Opening -> 8
        is Screen.Directory -> 9
        is Screen.SearchAll -> 10
        is Screen.New -> 11
        is Screen.ThreadList -> 12
        is Screen.Search -> 13
        is Screen.Panel -> 14
        is Screen.Thread -> 15
        is Screen.Account -> 16
        is Screen.AppSettings -> 17
        is Screen.Profile -> 18
        is Screen.Notices -> 19
        is Screen.Viewer -> 20
        is Screen.Video -> 21
        is Screen.Failed -> 22
        Screen.Diagnostics -> 23
        Screen.Terms -> 24
        is Screen.AgeClosed -> 25
        is Screen.SelectText -> 26
        is Screen.Pick -> 27
    }

    @Test
    fun everyKindIsListed() {
        assertEquals((0..27).toList(), all.map(::kind))
    }

    @Test
    fun theTopBarGivesWayOnlyInAShortWindowWithTheKeyboardUpAndNoFieldInIt() {
        for (s in all) {
            val field = s is Screen.Search || s is Screen.SearchAll || s is Screen.Pick
            // The keyboard down: always shown.
            assertTrue("$s", LayoutRules.topBarShown(s, 387, 0, listSearch = false))
            // A phone upright with the keyboard: shown.
            assertTrue("$s", LayoutRules.topBarShown(s, 915, 300, listSearch = false))
            // Phone landscape (387 dp, a 263 dp keyboard) and the small window: hidden unless it is a field.
            assertEquals("$s", field, LayoutRules.topBarShown(s, 387, 263, listSearch = false))
            assertEquals("$s", field, LayoutRules.topBarShown(s, 411, 263, listSearch = false))
            // The boundary: 240 dp left keeps it, 239 hides it.
            assertTrue("$s", LayoutRules.topBarShown(s, 540, 300, listSearch = false))
            assertEquals("$s", field, LayoutRules.topBarShown(s, 539, 300, listSearch = false))
        }
        // The room list's search field is its bar: never hidden while open.
        assertTrue(LayoutRules.topBarShown(Screen.Home("S"), 387, 263, listSearch = true))
        assertTrue(LayoutRules.barHoldsInput(Screen.Home("S"), listSearch = true))
        assertFalse(LayoutRules.barHoldsInput(Screen.Home("S"), listSearch = false))
        // The flag speaks for the list's bar only.
        assertFalse(LayoutRules.topBarShown(Screen.Room("S", "R"), 387, 263, listSearch = true))
    }

    @Test
    fun twoPanesOnAWideAndTallWindowForTheListAndWhatOpensOverARoom() {
        for (s in all) {
            val belongs = s::class in beside
            assertEquals("$s", belongs, LayoutRules.besideList(s))
            // Tablet landscape, an unfolded foldable.
            assertEquals("$s", belongs, LayoutRules.twoPanes(1280, 800, s))
            assertEquals("$s", belongs, LayoutRules.twoPanes(840, 480, s))
            // Tablet upright, a phone in landscape, a phone upright, the small window.
            assertFalse("$s", LayoutRules.twoPanes(800, 1280, s))
            assertFalse("$s", LayoutRules.twoPanes(866, 387, s))
            assertFalse("$s", LayoutRules.twoPanes(411, 915, s))
            assertFalse("$s", LayoutRules.twoPanes(411, 411, s))
            // The boundaries.
            assertFalse("$s", LayoutRules.twoPanes(839, 800, s))
            assertFalse("$s", LayoutRules.twoPanes(1280, 479, s))
        }
    }

    @Test
    fun theListPaneIsAboutAThirdBetween320And400() {
        assertEquals(320, LayoutRules.listPaneDp(840))
        assertEquals(320, LayoutRules.listPaneDp(889))
        assertEquals(324, LayoutRules.listPaneDp(900))
        assertEquals(360, LayoutRules.listPaneDp(1000))
        assertEquals(400, LayoutRules.listPaneDp(1112))
        assertEquals(400, LayoutRules.listPaneDp(1280))
        assertEquals(400, LayoutRules.listPaneDp(2560))
    }

    @Test
    fun theListIsVisibleAsTheScreenOrBesideIt() {
        for (s in all) {
            // One pane: the list is on screen only as the screen.
            assertEquals("$s", s is Screen.Home, LayoutRules.listVisible(s, twoPanes = false))
            // Two panes: beside a room and what opens over it.
            assertEquals("$s", s::class in beside, LayoutRules.listVisible(s, twoPanes = true))
        }
    }

    @Test
    fun theOpenRoomIsTheListsOnlyMarkAndOnlyBesideIt() {
        for (s in all) {
            assertNull("$s", LayoutRules.selectedRoom(s, twoPanes = false))
            val expected = if (s::class in beside && s !is Screen.Home && s !is Screen.Opening) "R" else null
            assertEquals("$s", expected, LayoutRules.selectedRoom(s, twoPanes = true))
        }
    }

    @Test
    fun theListsSheetsCloseWheneverTheListIsNotOnScreen() {
        val room = Screen.Room("S", "R")
        fun closes(screen: Screen, w: Int, h: Int) = LayoutRules.listSheetsClose(LayoutRules.listVisible(screen, LayoutRules.twoPanes(w, h, screen)))
        // On screen: kept (the list; a room beside it; a rotation that keeps two panes).
        assertFalse(closes(Screen.Home("S"), 411, 915))
        assertFalse(closes(room, 1280, 800))
        assertFalse(closes(room, 840, 1100))
        // A navigation takes the list away: closed (a room over the list on a phone, a screen of the whole window).
        assertTrue(closes(room, 411, 915))
        assertTrue(closes(Screen.Account("S"), 1280, 800))
        // A narrower window takes it away alike (two panes to one with a room open): closed, not kept hidden.
        assertTrue(closes(room, 800, 1280))
        assertTrue(LayoutRules.listSheetsClose(listVisible = false))
        assertFalse(LayoutRules.listSheetsClose(listVisible = true))
    }

    @Test
    fun theListAsksTheScreenBesideItBeforeItOpensAnything() {
        for (s in all) {
            assertFalse("$s", LayoutRules.listOpensAsk(twoPanes = false, screen = s))
            assertEquals("$s", s !is Screen.Home, LayoutRules.listOpensAsk(twoPanes = true, screen = s))
        }
    }

    @Test
    fun theRowOfTheRoomThatIsTheScreenOpensNothing() {
        assertFalse(LayoutRules.rowTapOpens(Screen.Room("S", "R"), "R"))
        assertTrue(LayoutRules.rowTapOpens(Screen.Room("S", "R"), "Q"))
        // Over that room the tap shows the room.
        for (s in all.filter { it !is Screen.Room }) assertTrue("$s", LayoutRules.rowTapOpens(s, "R"))
    }

    @Test
    fun theCallButtonIsInTheBarWhereTheNameKeepsItsRoom() {
        val room = Screen.Room("S", "R")
        fun shown(width: Int, font: Float, height: Int = 800) = LayoutRules.callInBar(LayoutRules.screenPaneDp(width, height, room), font)
        // width: at font 1.0, 1.3, 2.0
        val table = mapOf(
            320 to listOf(false, false, false),
            355 to listOf(false, false, false),
            356 to listOf(true, false, false),
            360 to listOf(true, false, false),
            411 to listOf(true, true, false),
            600 to listOf(true, true, true),
        )
        for ((width, want) in table) assertEquals("$width", want, listOf(1.0f, 1.3f, 2.0f).map { shown(width, it) })
        // A font below the usual one takes nothing from the name.
        assertFalse(shown(355, 0.85f))
        // Two panes at 840: the screen's pane is the window less the list.
        assertEquals(840 - LayoutRules.listPaneDp(840), LayoutRules.screenPaneDp(840, 800, room))
        assertEquals(listOf(true, true, true), listOf(1.0f, 1.3f, 2.0f).map { shown(840, it) })
        // A window too low for two panes, or a screen that takes it all.
        assertEquals(840, LayoutRules.screenPaneDp(840, 400, room))
        assertEquals(840, LayoutRules.screenPaneDp(840, 800, Screen.Account("S")))
    }

    @Test
    fun theSidePaddingCentresContentInAWiderPane() {
        assertEquals(0, LayoutRules.sidePaddingDp(411, LayoutRules.LIST_DP))
        assertEquals(0, LayoutRules.sidePaddingDp(720, LayoutRules.LIST_DP))
        assertEquals(0, LayoutRules.sidePaddingDp(721, LayoutRules.LIST_DP))
        assertEquals(1, LayoutRules.sidePaddingDp(722, LayoutRules.LIST_DP))
        assertEquals(40, LayoutRules.sidePaddingDp(800, LayoutRules.LIST_DP))
        assertEquals(220, LayoutRules.sidePaddingDp(1280, LayoutRules.CHAT_DP))
        assertEquals(0, LayoutRules.sidePaddingDp(0, LayoutRules.FORM_DP))
        assertEquals(listOf(560, 720, 840), listOf(LayoutRules.FORM_DP, LayoutRules.LIST_DP, LayoutRules.CHAT_DP))
    }

    @Test
    fun theFieldIsServedFirstThenTheBarsThenTheTimelineThenTheOptionalLines() {
        // Dp as px (density 1): a field's row of 60, a message row of 48, the typing slot 20. The
        // composer's height is the field's row plus its bars as far as they fit (its Column, guarded below).
        val row = 48
        val field = 60
        val optional = listOf(0, 0, 20)
        // Phone landscape with the keyboard, 119 dp. No bars: the field and one row of messages;
        // the typing slot would leave the timeline less than a row, so it gives way.
        assertEquals(RoomColumn(59, listOf(true, true, false)), LayoutRules.roomColumn(119, field, optional, row))
        // An edit bar (52): the field and the bar whole, no timeline at all (never a sliver).
        assertEquals(RoomColumn(0, listOf(true, true, false)), LayoutRules.roomColumn(119, field + 52, optional, row))
        // Three quotes: the composer takes the whole column (the bars scroll in the 59 left); no timeline.
        assertEquals(RoomColumn(0, listOf(true, true, false)), LayoutRules.roomColumn(119, 119, optional, row))
        // A phone upright with the keyboard (a 463 dp column): a thread reply with "Also send" (48)
        // and three quotes (the bars' bound, 168), or an edit (52) with three quotes, show whole, and
        // so does every line.
        val quotes = QuoteBars.maxHeightDp(915)
        assertEquals(RoomColumn(463 - 276 - 20, listOf(true, true, true)), LayoutRules.roomColumn(463, field + 48 + quotes, optional, row))
        assertEquals(RoomColumn(463 - 280 - 20, listOf(true, true, true)), LayoutRules.roomColumn(463, field + 52 + quotes, optional, row))
        // Every optional line, as the old column.
        assertEquals(RoomColumn(700 - 60 - 140, listOf(true, true, true)), LayoutRules.roomColumn(700, 60, listOf(40, 80, 20), row))
        // The boundaries: the timeline at exactly a row; one pixel less, nothing.
        assertEquals(48, LayoutRules.roomColumn(108, 60, listOf(0, 0, 0), row).timelinePx)
        assertEquals(0, LayoutRules.roomColumn(107, 60, listOf(0, 0, 0), row).timelinePx)
        // An optional line shows while a row stays beside it; in order, one that does not fit leaves its height to the next.
        assertEquals(listOf(true), LayoutRules.roomColumn(128, 60, listOf(20), row).shown)
        assertEquals(listOf(false), LayoutRules.roomColumn(127, 60, listOf(20), row).shown)
        assertEquals(listOf(false, true), LayoutRules.roomColumn(160, 60, listOf(80, 20), row).shown)
        // A composer as tall as the column, or taller: no negative heights.
        assertEquals(0, LayoutRules.roomColumn(40, 60, listOf(10), row).timelinePx)
        assertEquals(listOf(false), LayoutRules.roomColumn(40, 60, listOf(10), row).shown)
    }

    private fun ui(name: String): String {
        val dir = listOf(java.io.File("src/main/kotlin/io/github/sokolcloud/rustket/ui"), java.io.File("app/src/main/kotlin/io/github/sokolcloud/rustket/ui")).first { it.isDirectory }
        return SourceGuard.stripComments(java.io.File(dir, name).readText())
    }

    private fun uiFiles(): List<java.io.File> {
        val dir = listOf(java.io.File("src/main/kotlin/io/github/sokolcloud/rustket/ui"), java.io.File("app/src/main/kotlin/io/github/sokolcloud/rustket/ui")).first { it.isDirectory }
        return dir.listFiles()!!.filter { it.extension == "kt" }
    }

    @Test
    fun theShellAsksTheRules() {
        val shell = ui("AppShell.kt")
        assertTrue(shell.contains("LayoutRules.twoPanes(window.widthDp, window.heightDp, screen)"))
        assertTrue(shell.contains("val listVisible = LayoutRules.listVisible(screen, twoPanes)"))
        // The list's sheets close whenever the list is not on screen, the first composition included: no memory of before.
        assertTrue(shell.contains("LaunchedEffect(listVisible) {\n            if (LayoutRules.listSheetsClose(listVisible)) {\n                prefsOpen = false\n                newOpen = false\n                core.closeRoomSheet()"))
        assertFalse(shell.contains("seen["))
        assertFalse(shell.contains("paneModeChanged"))
        assertTrue(shell.contains("LayoutRules.topBarShown(screen, window.heightDp, keyboardDp(), listSearch = search != null)"))
        assertTrue(shell.contains("LayoutRules.topBarShown(Screen.Home(entry.serverId), window.heightDp, keyboardDp(), listSearch = search != null)"))
        assertTrue(shell.contains(".width(LayoutRules.listPaneDp(window.widthDp).dp)"))
        assertTrue(shell.contains("selected = LayoutRules.selectedRoom(screen, twoPanes = true)"))
        assertTrue(shell.contains("CompositionLocalProvider(LocalWindowLayout provides window)"))
        // Derived: the keyboard's animation recomposes the shell only when an answer flips.
        assertTrue(shell.contains("derivedStateOf { LayoutRules.topBarShown("))
        // The list's sheets, its button and its search's Back follow "the list is visible", not "the screen is the list".
        assertTrue(shell.contains("if (listVisible) RoomSheetHost(core)"))
        assertTrue(shell.contains("if (prefsOpen && shownPrefs != null && listVisible)"))
        assertTrue(shell.contains("if (newOpen && listVisible && entry != null && newEntries.isNotEmpty())"))
        assertTrue(shell.contains("if (!twoPanes && listVisible && newOffered) NewButton(onNew)"))
        assertTrue(shell.contains("BackHandler(enabled = backCloses, onBack = close)"))
        assertTrue(shell.contains("SearchBar(core, entry, search, backCloses = screen is Screen.Home)"))
        assertFalse(shell.contains("if (screen is Screen.Home) RoomSheetHost"))
        assertFalse(shell.contains("LaunchedEffect(screen is Screen.Home)"))
        // Each pane takes its own side's insets.
        assertTrue(shell.contains(".consumeWindowInsets(WindowInsets.safeDrawing.only(WindowInsetsSides.End))"))
        assertTrue(shell.contains("Modifier.consumeWindowInsets(WindowInsets.safeDrawing.only(WindowInsetsSides.Start))"))
        // One snackbar host, the main pane's, in both modes.
        assertEquals(1, Regex("""SnackbarHost\(""").findAll(shell).count())
        // It stands above the keyboard and above a room's composer, which tells its height.
        assertTrue(shell.contains("snackbarHost = { SnackbarHost(snackbar, modifier = Modifier.aboveComposer(composerEdge)) }"))
        assertTrue(shell.contains("LocalComposerEdge provides composerEdge"))
        assertTrue(ui("RoomScreen.kt").contains("{ Column(Modifier.boundedTo(Widths.Chat).tellsComposerEdge()) { composer() } },"))
        val edge = ui("ComposerEdge.kt")
        assertTrue(edge.contains(".imePadding().layout {"))
        // The Scaffold has taken the bar at the bottom from the constraints already.
        assertTrue(edge.contains("val room = constraints.maxHeight - bars.getTop(this)\n"))
        assertFalse(edge.contains("getBottom"))
    }

    /** A notice stands on the composer's upper edge, and whole on the screen where the composer leaves no room for it. */
    @Test
    fun aNoticeIsLiftedOverTheComposer() {
        assertEquals(170, SheetRules.noticeLift(composer = 170, notice = 150, room = 1700))
        assertEquals(0, SheetRules.noticeLift(composer = 0, notice = 150, room = 1700))
        assertEquals(0, SheetRules.noticeLift(composer = 170, notice = 0, room = 1700))
        // At 200 % in a low window over the keyboard.
        assertEquals(50, SheetRules.noticeLift(composer = 280, notice = 250, room = 300))
        assertEquals(0, SheetRules.noticeLift(composer = 280, notice = 350, room = 300))
    }

    /** What the app does itself on old systems, and leaves to the newer ones. */
    @Test
    fun oldSystemsGetWhatTheNewerOnesDo() {
        for (sdk in listOf(26, 27)) {
            assertTrue(OldAndroidRules.contentTakesFocus(sdk))
            assertTrue(OldAndroidRules.blackBar(sdk, keyboard = true, side = true))
            assertFalse(OldAndroidRules.blackBar(sdk, keyboard = false, side = true))
            assertFalse(OldAndroidRules.blackBar(sdk, keyboard = true, side = false))
        }
        for (sdk in 28..37) {
            assertFalse(OldAndroidRules.contentTakesFocus(sdk))
            assertFalse(OldAndroidRules.blackBar(sdk, keyboard = true, side = true))
        }
        assertTrue(OldAndroidRules.sheetNeedsGround(28, bottom = true))
        assertFalse(OldAndroidRules.sheetNeedsGround(28, bottom = false))
        assertFalse(OldAndroidRules.sheetNeedsGround(29, bottom = true))
        // Every sheet's content has the ground: AccessibilityGuardTest finds `sheetSides` in each.
        assertTrue(Regex("""fun Modifier\.sheetSides\(\): Modifier \{\s+ButtonsGround\(\)""").containsMatchIn(ui("Sheets.kt")))
        assertTrue(Regex("""if \(movedToOwnTask\(\)\) return\s+contentTakesFocus\(\)""").containsMatchIn(ui("../MainActivity.kt")))
        assertTrue(ui("../MainActivity.kt").contains("if (OldAndroidRules.buttonsTurnWhite(Build.VERSION.SDK_INT)) BlackBarUnderKeyboard()"))
    }

    /** Lines no other test runs: the account in use is kept on the device, and the button says "Sign out". */
    @Test
    fun theAppKeepsTheLastAccountAndNamesTheSignOut() {
        assertTrue(ui("../RustketApp.kt").contains("lastAccount = SavedLastAccount(this),"))
        val button = ui("HomeScreen.kt").substringAfter("private fun LogoutButton(").substringBefore("\n}\n")
        assertTrue(button.contains("label = str(R.string.mobile_account_sign_out),"))
    }

    @Test
    fun everyOpenOfTheListPaneAsksTheScreenBesideIt() {
        val shell = ui("AppShell.kt")
        assertTrue(shell.contains("val beside = screen.takeIf { LayoutRules.listOpensAsk(twoPanes, it) }"))
        // Remembered: a new gate would recompose every row of the list at each snapshot.
        assertTrue(shell.contains("val listGate = remember(beside, core) { ListGate(beside, core::holdsLeave) }"))
        assertTrue(shell.contains("CompositionLocalProvider(LocalListGate provides gate)"))
        assertTrue(shell.contains("gate = listGate,"))
        // Each way the list leaves the screen beside it, through the gate.
        val opens = mapOf(
            "AppShell.kt" to listOf(
                "listGate.open { core.openNew(entry.serverId, kind) }",
                "gate.open { core.openDirectory(selected.serverId) }",
                "gate.open { core.openAccountScreen(serverId) }",
                "if (account === selected) core.select(account.serverId) else gate.open { core.select(account.serverId) }",
                "gate.open { core.openAddServer() }",
            ),
            "RoomListScreen.kt" to listOf("gate.openRoom(row.rid) { core.openRoom(serverId, row) }"),
            // Found rows drop what was over the list (the directory's own rows in Find.kt do not).
            "Find.kt" to listOf("gate.open { core.openTarget(serverId, line.target, title, fromList = true) }"),
            "SearchAll.kt" to listOf("gate.open { core.openSearchAll(serverId, text) }"),
        )
        for ((file, needles) in opens) {
            val text = ui(file)
            for (n in needles) assertTrue("$file: $n", text.contains(n))
        }
        // No open of these outside the gate in the list's files.
        val bare = Regex("""(?<!\{ )core\.(openRoom\(serverId, row\)|openTarget\(serverId, line|openSearchAll\(serverId, text|openDirectory\(|openNew\(|openAccountScreen\(|openAddServer\()""")
        for (file in opens.keys) assertFalse(file, bare.containsMatchIn(ui(file)))
        // The workspace switch: only the same workspace (nothing leaves) is not asked. AddServerScreen's
        // own select is not the list pane's (it is not read here).
        assertEquals(1, Regex("""(?<!\{ )core\.select\(""").findAll(shell).count())
        assertTrue(shell.contains("if (account === selected) core.select(account.serverId)"))
        assertEquals(2, Regex("""gate\.open \{ core\.openAccountScreen\(serverId\) \}""").findAll(shell).count())
        assertEquals(2, Regex("""gate\.open \{ core\.openTarget\(serverId, line\.target, title, fromList = true\)""").findAll(ui("Find.kt")).count())
        // The directory's own rows keep the directory under the room they open (Back returns to it).
        assertEquals(2, Regex("""core\.openTarget\(serverId, (it|target), row\.title\)""").findAll(ui("Find.kt")).count())
        val common = ui("Common.kt")
        assertTrue(common.contains("if (beside == null || !holds(beside)) action()"))
        assertTrue(common.contains("if (beside != null && !LayoutRules.rowTapOpens(beside, rid)) return"))
    }

    @Test
    fun noScreenReadsTheWindowItself() {
        for (f in uiFiles()) {
            val text = SourceGuard.stripComments(f.readText())
            if (f.name != "AppShell.kt") {
                // A sheet hangs in a window of its own, outside of the screens: how far it is from the window's sides.
                if (f.name != "Sheets.kt") assertFalse(f.name, text.contains("containerSize"))
                assertFalse(f.name, text.contains("screenWidthDp") || text.contains("screenHeightDp"))
                assertFalse(f.name, text.contains("WindowSizeClass"))
            }
            if (f.name != "Common.kt") assertFalse(f.name, text.contains("BoxWithConstraints"))
            // The keyboard's height: the shell's rule, and the suggestions' popup that sits above it.
            if (f.name != "AppShell.kt" && f.name != "Suggestions.kt") assertFalse(f.name, text.contains("WindowInsets.ime"))
        }
    }

    @Test
    fun theRoomsColumnServesTheComposerFirst() {
        val room = ui("RoomScreen.kt")
        assertTrue(room.contains("    RoomColumn(\n"))
        assertFalse(room.contains(".imePadding(),\n    ) {\n        ConnectionStrip"))
        // The composer may take the whole column (no fixed line height: its field row is its own, at any font scale).
        val composer = room.indexOf("val composerP = slots[4].first().measure(line(total))")
        val plan = room.indexOf("LayoutRules.roomColumn(total, composerP.height, optional.map { it.height }, row)")
        val timeline = room.indexOf("slots[2].first().measure(Constraints.fixed(width, plan.timelinePx))")
        assertTrue(composer in 0 until plan)
        assertTrue(plan < timeline)
        assertFalse(room.contains("COMPOSER_LINE_DP"))
        // In the composer one weighted column above the field: the uploads (unweighted) in it, then
        // the bars, weighted and scrolling in what is left; the field's row the only unweighted child after it.
        val above = room.indexOf("Column(modifier = Modifier.fillMaxWidth()) {\n        Column(Modifier.fillMaxWidth().weight(1f, fill = false)) {\n            UploadsStrip(session, header, uploadsMax)")
        val bars = room.indexOf("            Column(Modifier.fillMaxWidth().weight(1f, fill = false).verticalScroll(rememberScrollState())) {")
        val field = room.indexOf("        }\n        Row(verticalAlignment = Alignment.Bottom, modifier = Modifier.padding(start = 8.dp, end = 4.dp, bottom = 4.dp))")
        assertTrue(above >= 0)
        assertTrue(bars in above until field)
        assertEquals(2, Regex("""weight\(1f, fill = false\)""").findAll(room).count())
        // The jump button and the reveal line sit in the chat's column.
        val col = room.indexOf("Box(Modifier.fillMaxSize().padding(horizontal = side)) {")
        assertTrue(col >= 0)
        assertTrue(room.indexOf("JumpToBottom(newBelow") > col)
        assertTrue(room.indexOf(".semantics { contentDescription = loadingOlder }") > col)
    }

    @Test
    fun theFormsFieldsComeIntoViewWithTheirLabel() {
        val common = ui("Common.kt")
        assertTrue(common.contains("fun Modifier.wholeInView(): Modifier = composed {"))
        // Asked again when the keyboard opens or the window changes: the derived window, not each frame.
        assertTrue(common.contains("LaunchedEffect(focused, window) {"))
        assertTrue(common.contains("val window = LocalWindowLayout.current"))
        val uses = mapOf(
            "AddServerScreen.kt" to 1,
            "LoginScreen.kt" to 3,
            "NewRoom.kt" to 2,
            "Settings.kt" to 2,
        )
        for ((file, n) in uses) assertEquals(file, n, Regex("""\.wholeInView\(\)""").findAll(ui(file)).count())
    }

    @Test
    fun theScreensUseTheSharedWidths() {
        val uses = mapOf(
            "RoomScreen.kt" to listOf("BoundedRows(Widths.Chat)", "Modifier.boundedTo(Widths.Chat)"),
            "RoomListScreen.kt" to listOf("BoundedRows(Widths.List)"),
            "ThreadListScreen.kt" to listOf("BoundedRows(Widths.List", "Column(Modifier.boundedTo(Widths.List))", "HorizontalDivider(Modifier.boundedTo(Widths.List))"),
            "RoomDetails.kt" to listOf("BoundedRows(Widths.List, Modifier.fillMaxSize().padding(padding)", "BoundedRows(Widths.List, Modifier.weight(1f)"),
            "People.kt" to listOf("BoundedRows(Widths.List)", "item(key = MembersHead.SEARCH) { MembersSearch(m) }"),
            "MessageSearch.kt" to listOf("BoundedRows(\n        Widths.List,", ".boundedTo(Widths.List)"),
            "SearchAll.kt" to listOf("BoundedRows(Widths.List)", "Column(Modifier.boundedTo(Widths.List)) { StatusBlock(m, state) }"),
            "Find.kt" to listOf("BoundedRows(Widths.List)"),
            "Common.kt" to listOf(".widthIn(max = Widths.Form)"),
        )
        val own = Regex("""(widthIn|width|requiredWidth)\((max = )?(560|720|840)\.dp""")
        for ((file, needles) in uses) {
            val text = ui(file)
            for (n in needles) assertTrue("$file: $n", text.contains(n))
            assertFalse(file, own.containsMatchIn(text))
            // Rows are bounded by the content padding, never by bounding the scrolling list itself.
            assertFalse(file, Regex("""LazyColumn\([^)]*widthIn""").containsMatchIn(text))
        }
        // The widths have one home.
        val common = ui("Common.kt")
        assertTrue(common.contains("val Form: Dp = LayoutRules.FORM_DP.dp"))
        assertTrue(common.contains("val List: Dp = LayoutRules.LIST_DP.dp"))
        assertTrue(common.contains("val Chat: Dp = LayoutRules.CHAT_DP.dp"))
        assertTrue(common.contains("LayoutRules.sidePaddingDp(maxWidth.value.toInt(), max.value.toInt())"))
    }

    @Test
    fun theListsBottomSpaceIsTiedToTheButton() {
        val shell = ui("AppShell.kt")
        val list = ui("RoomListScreen.kt")
        // One answer for the button and for the list's room under it.
        assertTrue(shell.contains("val newOffered = entry != null && search == null && timed != null && NewRules.offered(timed.snapshot.abilities)"))
        assertTrue(shell.contains("floatingActionButton = { if (newOffered) NewButton(onNew) }"))
        assertTrue(shell.contains("RoomListScreen(core, entry, timed, listState, padding, newButton = newOffered, selected = LayoutRules.selectedRoom(screen, twoPanes = true))"))
        assertTrue(shell.contains("newOffered && listVisible, padding, onRemove = core::askRemove"))
        assertTrue(shell.contains("RoomListScreen(core, entry, timed, listState, padding, newButton = newButton, selected = null)"))
        assertTrue(list.contains("val bottom = if (newButton) NEW_BUTTON_SPACE else 0.dp"))
        assertEquals(2, Regex("""contentPadding = PaddingValues\(start = side, end = side, bottom = bottom\)""").findAll(list).count())
    }
}
