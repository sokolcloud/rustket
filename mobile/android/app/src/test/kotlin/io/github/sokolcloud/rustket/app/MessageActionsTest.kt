package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.BlockKind
import io.github.sokolcloud.rustket.ffi.Delivery
import io.github.sokolcloud.rustket.ffi.EncryptedReason
import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.MessageAction
import io.github.sokolcloud.rustket.ffi.MessageBody
import io.github.sokolcloud.rustket.ffi.ReactionStub
import io.github.sokolcloud.rustket.ffi.ReactionUsers
import io.github.sokolcloud.rustket.ffi.Reactor
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.SendAvailability
import io.github.sokolcloud.rustket.ffi.WhoReacted
import io.github.sokolcloud.rustket.waitUntil
import java.io.File
import java.time.ZoneId
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.job
import kotlinx.coroutines.runBlocking
import kotlin.concurrent.thread
import kotlin.coroutines.cancellation.CancellationException
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

/** Acting on a message: the menu, reactions, who reacted, edit, delete, the link (A6). */
class MessageActionsTest {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val posted = CopyOnWriteArrayList<LocalizedText>()
    private val room = FakeRoom()
    private val now = AtomicLong(1_000)
    private val composer = restedComposer()

    /** The app's scope of these tests: what runs there (a save) is seen to end. */
    private val appJob = SupervisorJob(scope.coroutineContext[Job])
    private val appScope = CoroutineScope(scope.coroutineContext + appJob)

    @After
    fun stop() = scope.cancel()

    private fun actions(handle: () -> RoomHandle? = { room }, send: SendAvailability? = SendAvailability.Allowed) =
        MessageActions(scope, appScope, handle, composer, { posted += it }, {}, { send }, clock = now::get)

    /**
     * The next edit, asked for once: [MessageActions.beginEdit] drops it while the one before is still
     * beginning, and one asked for until it takes could begin again after its save.
     */
    private suspend fun MessageActions.editAgain(id: String) {
        waitUntil("the edit before has begun") { scope.coroutineContext.job.children.all { it === appJob } }
        beginEdit(id)
        composer.state.await("editing again") { it.editing?.id == id }
    }

    private fun model(row: io.github.sokolcloud.rustket.ffi.MessageRow) = MessageModels.of(row, null)

    private fun chip(key: String, emoji: String, count: UInt = 1u, mine: Boolean = false, image: String? = null) =
        ReactionStub(key, emoji, image, count, mine)

    private fun open(a: MessageActions): MenuState.Open = runBlocking {
        a.menu.await("menu filled") { it is MenuState.Open && it.entries != null } as MenuState.Open
    }

    // The menu

    @Test
    fun theMenuIsWhatTheFacadeListsInItsOrderWithCopyTextWhereTheDesktopHasIt() {
        // The facade's order (React, ReplyInThread, Quote, …), not the enum's.
        val all = listOf(MessageAction.REACT, MessageAction.REPLY_IN_THREAD) + MessageAction.entries.filter { it != MessageAction.REACT && it != MessageAction.REPLY_IN_THREAD }
        assertEquals(
            listOf(
                MenuItem.REPLY_THREAD, MenuItem.QUOTE, MenuItem.REACTIONS, MenuItem.COPY_TEXT, MenuItem.SELECT_TEXT, MenuItem.COPY_LINK, MenuItem.EDIT,
                MenuItem.DELETE, MenuItem.FOLLOW, MenuItem.UNFOLLOW, MenuItem.REPORT, MenuItem.REPORT_USER, MenuItem.FORWARD, MenuItem.PIN, MenuItem.UNPIN,
                MenuItem.STAR, MenuItem.UNSTAR, MenuItem.MARK_UNREAD, MenuItem.START_DISCUSSION,
            ),
            MenuRules.entries(all, hasText = true),
        )
        // Someone else's message as the facade lists it: the reports after following, before a delete.
        assertEquals(
            listOf(
                MenuItem.REPLY_THREAD, MenuItem.QUOTE, MenuItem.COPY_TEXT, MenuItem.SELECT_TEXT, MenuItem.COPY_LINK, MenuItem.FOLLOW, MenuItem.REPORT,
                MenuItem.REPORT_USER, MenuItem.DELETE,
            ),
            MenuRules.entries(
                listOf(
                    MessageAction.REACT, MessageAction.REPLY_IN_THREAD, MessageAction.QUOTE, MessageAction.COPY_LINK, MessageAction.FOLLOW,
                    MessageAction.REPORT, MessageAction.REPORT_USER, MessageAction.DELETE,
                ),
                hasText = true,
            ),
        )
        // The new entries stand where the facade lists them, in the desktop's groups.
        val whole = MenuRules.entries(
            listOf(
                MessageAction.REACT, MessageAction.QUOTE, MessageAction.COPY_LINK, MessageAction.FORWARD, MessageAction.EDIT, MessageAction.PIN,
                MessageAction.UNSTAR, MessageAction.MARK_UNREAD, MessageAction.START_DISCUSSION, MessageAction.FOLLOW, MessageAction.REPORT, MessageAction.DELETE,
            ),
            hasText = true,
        )
        assertEquals(
            listOf(
                MenuItem.QUOTE, MenuItem.COPY_TEXT, MenuItem.SELECT_TEXT, MenuItem.COPY_LINK, MenuItem.FORWARD, MenuItem.EDIT, MenuItem.PIN,
                MenuItem.UNSTAR, MenuItem.MARK_UNREAD, MenuItem.START_DISCUSSION, MenuItem.FOLLOW, MenuItem.REPORT, MenuItem.DELETE,
            ),
            whole,
        )
        assertEquals("each group once", whole.map { it.group }.distinct().size, whole.zipWithNext().count { (a, b) -> a.group != b.group } + 1)
        assertEquals(listOf(MenuItem.REPORT), MenuRules.entries(listOf(MessageAction.REPORT), hasText = false))
        assertEquals(listOf(MenuItem.REPORT_USER), MenuRules.entries(listOf(MessageAction.REPORT_USER), hasText = false))
        // A read-only room's message: no Copy text before the reports' group.
        assertEquals(
            listOf(MenuItem.COPY_TEXT, MenuItem.SELECT_TEXT, MenuItem.COPY_LINK, MenuItem.FOLLOW, MenuItem.REPORT, MenuItem.REPORT_USER),
            MenuRules.entries(listOf(MessageAction.COPY_LINK, MessageAction.FOLLOW, MessageAction.REPORT, MessageAction.REPORT_USER), hasText = true),
        )
        assertTrue(MenuRules.quick(all))
        // Each action alone.
        assertEquals(listOf(MenuItem.QUOTE), MenuRules.entries(listOf(MessageAction.QUOTE), hasText = false))
        assertEquals(listOf(MenuItem.REACTIONS), MenuRules.entries(listOf(MessageAction.REACTIONS), hasText = false))
        assertEquals(listOf(MenuItem.COPY_LINK), MenuRules.entries(listOf(MessageAction.COPY_LINK), hasText = false))
        assertEquals(listOf(MenuItem.EDIT), MenuRules.entries(listOf(MessageAction.EDIT), hasText = false))
        assertEquals(listOf(MenuItem.DELETE), MenuRules.entries(listOf(MessageAction.DELETE), hasText = false))
        assertEquals(emptyList<MenuItem>(), MenuRules.entries(listOf(MessageAction.REACT), hasText = false))
        assertFalse(MenuRules.quick(listOf(MessageAction.QUOTE)))
        // Copy text before what follows it on the desktop, after what comes before it.
        assertEquals(listOf(MenuItem.COPY_TEXT, MenuItem.SELECT_TEXT, MenuItem.DELETE), MenuRules.entries(listOf(MessageAction.DELETE), hasText = true))
        assertEquals(listOf(MenuItem.QUOTE, MenuItem.COPY_TEXT, MenuItem.SELECT_TEXT), MenuRules.entries(listOf(MessageAction.QUOTE), hasText = true))
        assertEquals(listOf(MenuItem.COPY_TEXT, MenuItem.SELECT_TEXT), MenuRules.entries(emptyList(), hasText = true))
        assertEquals(emptyList<MenuItem>(), MenuRules.entries(emptyList(), hasText = false))
        // The facade's order is kept, not sorted again.
        assertEquals(
            listOf(MenuItem.DELETE, MenuItem.QUOTE),
            MenuRules.entries(listOf(MessageAction.DELETE, MessageAction.QUOTE), hasText = false),
        )
        for (item in MenuItem.entries) assertResolvable(text(item.key))
    }

    @Test
    fun theReportEntriesCloseTheMenuAndNameTheMessageOrItsAuthorOnTheirTimeline() = runBlocking<Unit> {
        room.actionsAnswer = { listOf(MessageAction.REPORT, MessageAction.REPORT_USER) }
        val a = actions()
        val row = message("m", 1, author = author("u-bob", name = "Bob"))
        a.openMenu(row, model(row), hasText = true)
        open(a)
        now.addAndGet(MenuRules.ARM_MS)
        val chosen = a.choose(MenuItem.REPORT_USER)!!
        assertEquals(MenuState.Closed, a.menu.value)
        // Nothing is sent by the menu itself: the sheet sends.
        assertTrue(room.calls.none { it.startsWith("report") })
        assertNull(a.delete.value)
        assertNull(a.who.value.takeIf { it != WhoState.Closed })
        val key = OpenRoom("srv", "R")
        val thread = OpenThread("srv", "R", "t1")
        assertEquals(ReportTarget.Message(key, null, "m"), ReportRules.ofMenu(MenuItem.REPORT, key, null, chosen.row))
        // The account reported is named by its user name, as the desktop names it (a display name or an alias can be anyone's).
        val named = ReportRules.ofMenu(MenuItem.REPORT_USER, key, thread, chosen.row) as ReportTarget.Author
        assertEquals(ReportTarget.Author(key, thread, "m", "u-bob"), named)
        assertEquals(text("moderation.report_user_title", "user" to "u-bob"), ReportRules.title(named))
        // An alias over the author's name: still the account's user name.
        val alias = message("a", 3, author = author("u-dan", name = "Not Dan"))
        assertEquals("u-dan", (ReportRules.ofMenu(MenuItem.REPORT_USER, key, null, alias) as ReportTarget.Author).name)
        // Without a user name: the display name.
        val noUser = message("n", 2, author = author("u-carol", name = "Carol").copy(username = null))
        assertEquals("Carol", (ReportRules.ofMenu(MenuItem.REPORT_USER, key, null, noUser) as ReportTarget.Author).name)
        // Without either: the plain title, no "Report " with an empty name.
        val none = message("z", 4, author = author("u-z", name = "").copy(username = null))
        val nameless = ReportRules.ofMenu(MenuItem.REPORT_USER, key, null, none) as ReportTarget.Author
        assertEquals("", nameless.name)
        assertEquals(text("moderation.act_report_user"), ReportRules.title(nameless))
        assertEquals(text("moderation.act_report_user"), ReportRules.title(ReportTarget.User("u-z", " ")))
        // The card's "Report user" names the account the same way: its user name, else its name, else the plain title.
        assertEquals(text("moderation.report_user_title", "user" to "bob"), ReportRules.title(ReportRules.ofCard(userCard(userId = "u-bob", username = "bob", name = "Bob"))))
        assertEquals(ReportTarget.User("u-c", "Carol"), ReportRules.ofCard(userCard(userId = "u-c", username = "", name = "Carol")))
        assertEquals(text("moderation.act_report_user"), ReportRules.title(ReportRules.ofCard(userCard(userId = "u-z", username = "", name = ""))))
        for (item in MenuItem.entries - listOf(MenuItem.REPORT, MenuItem.REPORT_USER)) assertNull("$item", ReportRules.ofMenu(item, key, null, row))
    }

    /** A write that may have happened, one that did not leave the device, one refused: with the sentence of each. */
    private val failures = listOf(
        FfiException.Network("cut") to "mobile.action.maybe_done",
        FfiException.Server("the server failed (HTTP 502)") to "mobile.action.maybe_done",
        IllegalStateException("x") to "mobile.action.maybe_done",
        FfiException.NotConnected() to "mobile.admin.not_connected",
        FfiException.Refused(Refusal.NOT_ALLOWED) to "admin.not_allowed",
    )

    /** Opens the menu of message "m" with [action] alone and taps [item]. */
    private suspend fun tap(a: MessageActions, action: MessageAction, item: MenuItem) {
        room.actionsAnswer = { listOf(action) }
        val row = message("m", 1)
        a.openMenu(row, model(row), hasText = false)
        a.menu.await("filled") { (it as? MenuState.Open)?.entries == listOf(item) }
        now.addAndGet(MenuRules.ARM_MS)
        assertNotNull(a.choose(item))
        assertEquals(MenuState.Closed, a.menu.value)
    }

    @Test
    fun aPinAndAStarAskForWhatTheEntrySaysAndSayARefusal() = runBlocking<Unit> {
        val a = actions()
        for ((action, item, call) in listOf(
            Triple(MessageAction.PIN, MenuItem.PIN, "pin:m|true"),
            Triple(MessageAction.UNPIN, MenuItem.UNPIN, "pin:m|false"),
            Triple(MessageAction.STAR, MenuItem.STAR, "star:m|true"),
            Triple(MessageAction.UNSTAR, MenuItem.UNSTAR, "star:m|false"),
        )) {
            tap(a, action, item)
            waitUntil(call) { room.calls.last() == call }
        }
        assertTrue("nothing is said of one taken", posted.isEmpty())
        for ((action, item) in listOf(MessageAction.PIN to MenuItem.PIN, MessageAction.STAR to MenuItem.STAR)) {
            for ((e, sentence) in failures) {
                posted.clear()
                room.markAnswer = { throw e }
                tap(a, action, item)
                waitUntil("said") { posted.isNotEmpty() }
                assertEquals("$item $e", listOf(text(sentence)), posted.toList())
            }
        }
    }

    @Test
    fun aHandleReleasedWithTheRoomSaysNothing() = runBlocking<Unit> {
        var left = false
        val a = actions(handle = { room.takeUnless { left } })
        val gate = CompletableDeferred<Unit>()
        room.reactAnswer = { _, _, _ -> gate.await(); throw IllegalStateException("released") }
        a.tapChip("m", chip(":x:", "❌"))
        a.busy.await("asked") { it.isNotEmpty() }
        left = true
        gate.complete(Unit)
        a.busy.await("answered") { it.isEmpty() }
        assertTrue(posted.isEmpty())
    }

    @Test
    fun markUnreadIsAskedBeforeTheRoomIsLeftAndItsFailureIsStillSaid() = runBlocking<Unit> {
        val order = CopyOnWriteArrayList<String>()
        val said = CopyOnWriteArrayList<LocalizedText>()
        val answer = CompletableDeferred<Unit>()
        var failure: Exception = FfiException.Network("cut")
        room.markAnswer = { order += it; answer.await(); throw failure }
        var left = false
        val a = MessageActions(
            scope, appScope, { room.takeUnless { left } }, composer, { if (!left) posted += it }, {}, { SendAvailability.Allowed },
            tell = { said += it },
            leave = { order += "left"; left = true },
            clock = now::get,
        )
        tap(a, MessageAction.MARK_UNREAD, MenuItem.MARK_UNREAD)
        // Asked at once, on this thread: the room's handle ends right after.
        assertEquals(listOf("unread:m", "left"), order.toList())
        answer.complete(Unit)
        waitUntil("said") { said.isNotEmpty() }
        assertEquals(listOf(text("mobile.action.maybe_unread")), said.toList())
        for ((e, sentence) in listOf(
            FfiException.NotConnected() to "app.mark_unread_failed",
            FfiException.Refused(Refusal.NOT_ALLOWED) to "app.mark_unread_failed",
            IllegalStateException("x") to "mobile.action.maybe_unread",
        )) {
            left = false
            said.clear()
            failure = e
            tap(a, MessageAction.MARK_UNREAD, MenuItem.MARK_UNREAD)
            assertTrue("the room is left whatever the answer", left)
            waitUntil("said") { said.isNotEmpty() }
            assertEquals("$e", listOf(text(sentence)), said.toList())
        }
    }

    @Test
    fun forwardIsChosenByTheFacadeFirst() = runBlocking<Unit> {
        val a = actions()
        assertTrue(a.chooseForward("m"))
        assertEquals("forward:m", room.calls.last())
        room.markAnswer = { throw FfiException.Refused(Refusal.ENCRYPTED) }
        assertFalse(a.chooseForward("m"))
        assertEquals(1, posted.size)
        assertFalse("the room was left", actions(handle = { null }).chooseForward("m"))
    }

    @Test
    fun theMenuOpensAtOnceAndTakesNoTapUntilItFilledAMomentAgo() = runBlocking<Unit> {
        val answer = CompletableDeferred<List<MessageAction>>()
        room.actionsAnswer = { answer.await() }
        val a = actions()
        val row = message("m", 1)
        a.openMenu(row, model(row), hasText = true)
        val waiting = a.menu.value as MenuState.Open
        assertNull("empty while the answer is awaited", waiting.entries)
        assertFalse(waiting.takesTap(now.get()))
        assertNull(a.choose(MenuItem.COPY_TEXT))
        assertNull(a.choose(MenuItem.DELETE))
        answer.complete(listOf(MessageAction.REACT, MessageAction.DELETE))
        val filled = open(a)
        assertEquals(listOf(MenuItem.COPY_TEXT, MenuItem.SELECT_TEXT, MenuItem.DELETE), filled.entries)
        assertTrue(filled.quick)
        // A tap at the moment it filled was meant for the empty menu.
        assertNull(a.choose(MenuItem.DELETE))
        assertNull(a.delete.value)
        now.addAndGet(MenuRules.ARM_MS)
        // Not listed: nothing.
        assertNull(a.choose(MenuItem.EDIT))
        assertNotNull(a.choose(MenuItem.DELETE))
        assertEquals(MenuState.Closed, a.menu.value)
        assertEquals(DeleteState("m", fromEdit = false), a.delete.value)
        // Asked again each time the menu opens.
        a.openMenu(row, model(row), hasText = true)
        waitUntil("asked twice") { room.calls.count { it == "actions:m" } == 2 }
    }

    @Test
    fun aMessageGoneClosesTheMenuWithItsSentence() = runBlocking<Unit> {
        room.actionsAnswer = { throw FfiException.Refused(Refusal.MESSAGE_GONE) }
        val a = actions()
        val row = message("m", 1)
        a.openMenu(row, model(row), hasText = true)
        a.menu.await("closed") { it == MenuState.Closed }
        waitUntil("said") { posted.isNotEmpty() }
        assertEquals(listOf(text("mobile.refusal.message_gone")), posted.toList())
        posted.clear()
        room.actionsAnswer = { throw FfiException.Network("cut") }
        a.openMenu(row, model(row), hasText = true)
        waitUntil("no answer said") { posted.isNotEmpty() }
        assertEquals(listOf(text("errors.network")), posted.toList())
        // A released handle (the room left): closed without a word.
        posted.clear()
        room.actionsAnswer = { throw IllegalStateException("released") }
        a.openMenu(row, model(row), hasText = true)
        a.menu.await("closed") { it == MenuState.Closed }
        delay(50)
        assertTrue(posted.isEmpty())
    }

    @Test
    fun aRowTheFacadeListsNothingForOffersOnlyWhatTheRowAlreadyOffers() = runBlocking<Unit> {
        val a = actions()
        val failed = Delivery.Failed(ErrorInfo(ErrorKind.Network, null))
        for (row in listOf(
            message("s", 1, delivery = Delivery.Sending),
            message("f", 1, delivery = failed),
            message("e", 1, ephemeral = true),
            message("y", 1, body = MessageBody.System(text("room_render.sys.uj"))),
            message("r", 1, body = MessageBody.Removed),
        )) {
            assertFalse(row.id, MenuRules.mayAct(row))
            a.openMenu(row, model(row), hasText = true)
            val m = a.menu.value as MenuState.Open
            assertEquals(row.id, listOf(MenuItem.COPY_TEXT, MenuItem.SELECT_TEXT), m.entries)
            assertFalse(m.quick)
            assertTrue("taken at once", m.takesTap(now.get()))
            a.dismissMenu()
            a.openMenu(row, model(row), hasText = false)
            assertEquals(row.id, MenuState.Closed, a.menu.value)
        }
        assertTrue("never asked", room.calls.none { it.startsWith("actions:") })
        assertTrue(MenuRules.mayAct(message("x", 1, body = MessageBody.Encrypted(EncryptedReason.LOCKED))))
        // Sent, but the facade lists nothing now: the app's own entries alone, or no menu.
        room.actionsAnswer = { emptyList() }
        val row = message("m", 1)
        a.openMenu(row, model(row), hasText = true)
        assertEquals(listOf(MenuItem.COPY_TEXT, MenuItem.SELECT_TEXT), open(a).entries)
        a.openMenu(row, model(row), hasText = false)
        a.menu.await("no menu") { it == MenuState.Closed }
    }

    @Test
    fun aLateAnswerFillsOnlyTheMenuItWasAskedFor() = runBlocking<Unit> {
        val first = CompletableDeferred<List<MessageAction>>()
        room.actionsAnswer = { id -> if (id == "a") first.await() else listOf(MessageAction.DELETE) }
        val a = actions()
        val ra = message("a", 1)
        val rb = message("b", 2)
        a.openMenu(ra, model(ra), hasText = false)
        a.openMenu(rb, model(rb), hasText = false)
        assertEquals("b", open(a).id)
        first.complete(listOf(MessageAction.QUOTE))
        delay(50)
        val m = a.menu.value as MenuState.Open
        assertEquals("b", m.id)
        assertEquals(listOf(MenuItem.DELETE), m.entries)
    }

    // Reactions

    @Test
    fun aChipSetsOrRemovesByItsKeyShowsBusyAndTakesNoSecondTap() = runBlocking<Unit> {
        val gate = CompletableDeferred<Unit>()
        room.reactAnswer = { _, _, _ -> gate.await() }
        val a = actions()
        val given = chip(":+1:", "👍️", 2u, mine = true)
        val other = chip(":tada:", "🎉")
        a.tapChip("m", given)
        waitUntil("called") { "react:m|:+1:|false" in room.calls }
        assertTrue(ReactRules.busy(a.busy.value, "m", given))
        assertFalse("another message", ReactRules.busy(a.busy.value, "n", given))
        assertFalse("another chip", ReactRules.busy(a.busy.value, "m", other))
        // A second tap while busy: no second call.
        a.tapChip("m", given)
        a.chooseQuick("👍", listOf(given))
        delay(50)
        assertEquals(1, room.calls.count { it.startsWith("react:") })
        gate.complete(Unit)
        a.busy.await("answered") { it.isEmpty() }
        // Not given: set, with the server's key as it came.
        a.tapChip("m", other)
        waitUntil("set") { "react:m|:tada:|true" in room.calls }
        a.busy.await("answered") { it.isEmpty() }
        assertTrue("no sentence for a success", posted.isEmpty())
    }

    @Test
    fun aRefusedReactionSaysWhyAndLeavesTheChip() = runBlocking<Unit> {
        room.reactAnswer = { _, _, _ -> throw FfiException.Refused(Refusal.UNKNOWN_EMOJI) }
        val a = actions()
        a.tapChip("m", chip(":gone:", ":gone:", mine = true))
        waitUntil("said") { posted.isNotEmpty() }
        assertEquals(text("mobile.refusal.unknown_emoji"), posted.single())
        a.busy.await("not busy") { it.isEmpty() }
        for ((e, sentence) in failures) {
            posted.clear()
            room.reactAnswer = { _, _, _ -> throw e }
            a.tapChip("m", chip(":x:", "❌"))
            waitUntil("said") { posted.isNotEmpty() }
            assertEquals("$e", text(sentence), posted.single())
            a.busy.await("not busy") { it.isEmpty() }
        }
    }

    @Test
    fun theQuickRowMarksWhatWasGivenAndItsTapRemovesIt() = runBlocking<Unit> {
        assertEquals(listOf("👏", "👍", "😍", "😀", "🤔", "😃"), QuickRules.DEFAULT)
        val reactions = listOf(
            // The table's emoji carries a variation selector; the row's emoji may not.
            chip(":+1:", "👍️", 3u, mine = true),
            chip(":clap:", "👏", 1u, mine = false),
            // A custom emoji is never a Unicode one, whatever its text.
            chip(":smiley:", "😃", 1u, mine = true, image = "https://chat.example.com/emoji-custom/smiley.png"),
        )
        val row = QuickRules.row(QuickRules.DEFAULT, reactions)
        assertEquals(":+1:", row[1].givenKey)
        assertNull("given by others only", row[0].givenKey)
        assertNull(row[5].givenKey)
        assertEquals(":+1:" to false, QuickRules.tap(row[1]))
        assertEquals("👏" to true, QuickRules.tap(row[0]))
        // Through the menu: the tap closes it and calls once.
        room.actionsAnswer = { listOf(MessageAction.REACT) }
        val a = actions()
        val m = message("m", 1, reactions = reactions)
        a.openMenu(m, model(m), hasText = false)
        open(a)
        now.addAndGet(MenuRules.ARM_MS)
        a.chooseQuick("👍", reactions)
        assertEquals(MenuState.Closed, a.menu.value)
        waitUntil("removed") { "react:m|:+1:|false" in room.calls }
        a.busy.await("answered") { it.isEmpty() }
        a.openMenu(m, model(m), hasText = false)
        open(a)
        now.addAndGet(MenuRules.ARM_MS)
        a.chooseQuick("👏", reactions)
        waitUntil("added") { "react:m|👏|true" in room.calls }
    }

    @Test
    fun thePickerReactsOnceForItsMessageAndCloses() = runBlocking<Unit> {
        room.actionsAnswer = { listOf(MessageAction.REACT) }
        val a = actions()
        val m = message("m", 1)
        a.openMenu(m, model(m), hasText = false)
        open(a)
        // Not from an empty or just-filled menu.
        a.openPicker()
        assertNull(a.picker.value)
        now.addAndGet(MenuRules.ARM_MS)
        a.openPicker()
        assertEquals("m", a.picker.value)
        assertEquals(MenuState.Closed, a.menu.value)
        a.pick("other", "🎉", emptyList())
        assertEquals("m", a.picker.value)
        a.pick("m", "🎉", emptyList())
        assertNull(a.picker.value)
        a.pick("m", "🎉", emptyList())
        waitUntil("reacted") { "react:m|🎉|true" in room.calls }
        delay(50)
        assertEquals(1, room.calls.count { it.startsWith("react:") })
        // A menu without React offers neither the row nor the picker.
        room.actionsAnswer = { listOf(MessageAction.DELETE) }
        a.openMenu(m, model(m), hasText = false)
        open(a)
        now.addAndGet(MenuRules.ARM_MS)
        a.openPicker()
        assertNull(a.picker.value)
    }

    @Test
    fun thePickersEmojiAreKnownToTheServersTable() {
        val all = PickerEmoji.GROUPS.flatMap { it.emoji }
        assertTrue("about a hundred: ${all.size}", all.size in 90..130)
        assertEquals("no emoji twice", all.size, all.map(QuickRules::bare).toSet().size)
        for (g in PickerEmoji.GROUPS) assertResolvable(text(g.titleKey))
        // The core's table (rustket-core/data/emoji.tsv): what the facade maps to a server key.
        val fixtures = File(checkNotNull(System.getProperty("rustket.fixturesDir")) { "rustket.fixturesDir" })
        val table = fixtures.resolve("../../../rustket-core/data/emoji.tsv")
        assertTrue("$table", table.isFile)
        val known = table.readLines().mapNotNull { line ->
            val f = line.split('\t')
            if (f.size >= 3 && f[0] == "E") QuickRules.bare(f[2]) else null
        }.toSet()
        for (e in all + QuickRules.DEFAULT) assertTrue("$e is not in the table", QuickRules.bare(e) in known)
    }

    // Who reacted

    @Test
    fun whoReactedIsTheFacadesCopyInItsOrder() = runBlocking<Unit> {
        val gate = CompletableDeferred<Unit>()
        val custom = "https://chat.example.com/emoji-custom/parrot.gif"
        val name = "‮" + "x".repeat(300)
        val who = WhoReacted(
            listOf(
                ReactionUsers(":+1:", "👍️", null, 120u, true, listOf(Reactor("alice", "Alice", "https://chat.example.com/avatar/alice")), 119u),
                ReactionUsers(":parrot:", ":parrot:", custom, 1u, false, listOf(Reactor("bob", name, "https://chat.example.com/avatar/bob")), 0u),
            ),
            7u,
        )
        room.whoAnswer = { gate.await(); who }
        val a = actions()
        a.openWho("m")
        assertEquals(WhoState.Loading("m"), a.who.value)
        gate.complete(Unit)
        val ready = a.who.await("ready") { it is WhoState.Ready } as WhoState.Ready
        assertEquals(who, ready.who)
        assertEquals(custom, ready.who.reactions[1].imageUrl)
        assertEquals(text("mobile.room.more_reactions", "count" to "119"), RowTexts.moreReactions(ready.who.reactions[0].moreUsers))
        assertEquals(text("mobile.room.more_reactions", "count" to "7"), RowTexts.moreReactions(ready.who.moreReactions))
        assertNull(RowTexts.moreReactions(ready.who.reactions[1].moreUsers))
        assertTrue("the state names no user", "alice" !in ready.toString() && "x".repeat(10) !in ready.toString())
        // Refused: its sentence in the sheet.
        room.whoAnswer = { throw FfiException.Refused(Refusal.NOT_SENT) }
        a.openWho("m")
        assertEquals(WhoState.Failed("m", text("mobile.refusal.not_sent")), a.who.await("failed") { it is WhoState.Failed })
        room.whoAnswer = { throw FfiException.Network("cut") }
        a.openWho("m")
        assertEquals(WhoState.Failed("m", text("errors.network")), a.who.await("no answer") { it is WhoState.Failed })
        // Closed before the answer: it stays closed.
        val late = CompletableDeferred<Unit>()
        room.whoAnswer = { late.await(); who }
        a.openWho("m")
        a.dismissWho()
        late.complete(Unit)
        delay(50)
        assertEquals(WhoState.Closed, a.who.value)
    }

    // Edit

    @Test
    fun anEditTakesTheFieldAndKeepsTheDraftAndTheReplyAside() = runBlocking<Unit> {
        val a = actions()
        composer.type("my draft")
        composer.addQuote(QuoteDraft("q", "bob", "quoted"))
        room.sourceAnswer = { "old text\nsecond line" }
        a.beginEdit("m")
        composer.state.await("editing") { it.editing != null }
        val s = composer.state.value
        assertEquals("old text\nsecond line", s.text)
        assertEquals("old text", s.editing?.excerpt)
        assertTrue(s.quotes.isEmpty())
        assertEquals("my draft", s.draftText)
        assertEquals(listOf("q"), s.draftQuotes.map { it.id })
        assertFalse("unchanged", s.editing!!.changed)
        assertTrue("an emptied text may be saved (it asks to delete)", s.copy(text = "").canSend)
        // A send cannot start while editing: the button saves.
        assertNull(composer.begin(SendAvailability.Allowed))
        composer.type("new text")
        assertTrue(composer.state.value.editing!!.changed)
        composer.type("old text\nsecond line")
        assertFalse("back to the source", composer.state.value.editing!!.changed)
        composer.type("new text")
        a.save()
        waitUntil("saved") { "edit:m|new text" in room.calls }
        composer.state.await("left") { it.editing == null }
        assertEquals("my draft", composer.state.value.text)
        assertEquals(listOf("q"), composer.state.value.quotes.map { it.id })
        // Cancel brings them back too.
        a.beginEdit("m")
        composer.state.await("editing") { it.editing != null }
        composer.type("something else")
        a.cancelEdit()
        assertEquals("my draft", composer.state.value.text)
        assertNull(composer.state.value.editing)
        assertEquals(1, room.calls.count { it.startsWith("edit:") })
    }

    /** "Edit" on the message being edited asks for the field again and keeps what was typed. */
    @Test
    fun eachEditTakenIsSeenAndARestoredOneIsNone() {
        val c = restedComposer()
        c.type("draft")
        val seen = mutableListOf<Long>()
        fun begin(id: String) {
            assertTrue(c.beginEdit(id, "source of $id", "source of $id"))
            seen += c.state.value.editing!!.begun
        }
        begin("m")
        c.type("typed")
        val before = c.state.value
        begin("m")
        assertEquals(before.copy(editing = before.editing!!.copy(begun = seen.last())), c.state.value)
        begin("n")
        assertEquals("source of n", c.state.value.text)
        c.cancelEdit()
        begin("n")
        assertEquals("$seen", seen.distinct().sorted(), seen)
        assertTrue("$seen", seen.first() > 0)
        // Typing and a save are no new edit; none is taken while it saves.
        c.type("typed")
        c.beginSave()
        assertFalse(c.beginEdit("n", "x", "x"))
        assertFalse(c.beginEdit("m", "x", "x"))
        assertEquals(seen.last(), c.state.value.editing!!.begun)
        val restored = restedComposer()
        restored.restoreEdit(SavedEdit("m", "typed", true, "source"))
        assertEquals(0L, restored.state.value.editing!!.begun)
    }

    @Test
    fun aRefusedSourceSaysWhyAndLeavesTheComposer() = runBlocking<Unit> {
        val a = actions(send = SendAvailability.ReadOnly)
        composer.type("draft")
        for ((e, sentence) in listOf(
            FfiException.Refused(Refusal.MESSAGE_LOCKED) to text("mobile.refusal.message_locked"),
            FfiException.Refused(Refusal.ENCRYPTED) to text("mobile.refusal.encrypted"),
            FfiException.Refused(Refusal.ROOM_NOT_WRITABLE) to text("room_composer.block.read_only"),
            FfiException.MessageTooLong(5000u) to text("room_composer.too_long", "count" to 5000L),
            FfiException.EncryptionRequired() to text("e2e.composer_unavailable"),
            FfiException.Network("cut") to text("errors.network"),
        )) {
            posted.clear()
            room.sourceAnswer = { throw e }
            a.beginEdit("m")
            waitUntil("said") { posted.isNotEmpty() }
            assertEquals(sentence, posted.single())
            assertNull(composer.state.value.editing)
            assertEquals("draft", composer.state.value.text)
        }
    }

    @Test
    fun aSaveTakesOneCallAndEachOutcomeKeepsOrEndsTheEdit() = runBlocking<Unit> {
        val a = actions()
        composer.type("draft")
        a.beginEdit("m")
        composer.state.await("editing") { it.editing != null }
        // Refused as a command: its sentence, the text and the edit stay.
        val gate = CompletableDeferred<Unit>()
        room.editAnswer = { _, _ -> gate.await(); throw FfiException.Refused(Refusal.COMMAND_NOT_SENT) }
        composer.type("/shrug")
        a.save()
        waitUntil("asked") { room.calls.any { it.startsWith("edit:") } }
        assertTrue(composer.state.value.editing!!.saving)
        assertFalse("no second save while one runs", composer.state.value.canSend)
        a.save()
        // The field is read-only while it saves.
        composer.type("typed meanwhile")
        assertEquals("/shrug", composer.state.value.text)
        gate.complete(Unit)
        composer.state.await("refused") { it.editing?.saving == false }
        assertEquals(1, room.calls.count { it.startsWith("edit:") })
        assertEquals("/shrug", composer.state.value.text)
        assertEquals(text("mobile.refusal.command_not_sent"), composer.state.value.error)
        // Too long and a transport error: the same.
        room.editAnswer = { _, _ -> throw FfiException.MessageTooLong(10u) }
        a.save()
        composer.state.await("refused") { it.error == text("room_composer.too_long", "count" to 10L) }
        assertNotNull(composer.state.value.editing)
        for ((e, sentence) in failures) {
            composer.type("before $e")
            composer.type("/shrug")
            assertNull(composer.state.value.error)
            room.editAnswer = { _, _ -> throw e }
            a.save()
            composer.state.await("$e") { it.error == text(sentence) }
            assertFalse(composer.state.value.editing!!.saving)
            assertEquals("/shrug", composer.state.value.text)
        }
        // The message gone meanwhile: its sentence, the text stays to be copied.
        room.editAnswer = { _, _ -> throw FfiException.Refused(Refusal.MESSAGE_GONE) }
        a.save()
        composer.state.await("refused") { it.error == text("mobile.refusal.message_gone") }
        assertNotNull(composer.state.value.editing)
        // Emptied: the facade refuses it, and the question is whether to delete the message.
        room.editAnswer = { _, text -> if (text.isBlank()) throw FfiException.InvalidArgument("empty") }
        composer.type("  ")
        a.save()
        a.delete.await("asked") { it != null }
        assertEquals(DeleteState("m", fromEdit = true), a.delete.value)
        assertNull("no sentence besides the question", composer.state.value.error)
        assertNotNull(composer.state.value.editing)
        // Deleted from there: the edit ends, the draft comes back.
        a.confirmDelete()
        a.delete.await("done") { it == null }
        assertTrue("delete:m" in room.calls)
        assertNull(composer.state.value.editing)
        assertEquals("draft", composer.state.value.text)
    }

    @Test
    fun leavingAsksOnlyForAChangedEdit() = runBlocking<Unit> {
        val a = actions()
        assertFalse(a.holdLeave())
        a.beginEdit("m")
        composer.state.await("editing") { it.editing != null }
        assertFalse("unchanged: leaves without a question", a.holdLeave())
        assertFalse(a.leaving.value)
        composer.type("changed")
        assertTrue(EditRules.asksBeforeLeaving(composer.state.value))
        assertTrue(a.holdLeave())
        assertTrue(a.leaving.value)
        a.answerLeave(discard = false)
        assertFalse(a.leaving.value)
        assertEquals("changed", composer.state.value.text)
        assertTrue(a.holdLeave())
        a.answerLeave(discard = true)
        assertNull(composer.state.value.editing)
    }

    @Test
    fun anEditSurvivesARestoreAndNeverBecomesTheSavedDraft() = runBlocking<Unit> {
        val a = actions()
        composer.type("draft")
        composer.addQuote(QuoteDraft("q", "bob", "quoted"))
        room.sourceAnswer = { "source" }
        a.beginEdit("m")
        composer.state.await("editing") { it.editing != null }
        composer.type("edited")
        val saved = composer.savedEdit()
        assertEquals(SavedEdit("m", "edited", true, "source", base = "source"), saved)
        assertEquals("draft", composer.state.value.draftText)
        assertTrue("no text in toString", "edited" !in saved.toString() && "draft" !in composer.state.value.toString())
        // A new process: the draft and quotes come back first, then the edit takes the field.
        val restored = Composer()
        restored.restore(composer.state.value.draftText)
        restored.restoreQuotes(composer.state.value.draftQuotes)
        restored.restoreEdit(saved!!)
        val r = restored.state.value
        assertEquals("edited", r.text)
        assertEquals("draft", r.draftText)
        assertEquals(listOf("q"), r.draftQuotes.map { it.id })
        assertTrue(r.editing!!.changed)
        // The core's draft read when the room opens goes aside, not into the edited text.
        val fresh = Composer()
        fresh.restoreEdit(SavedEdit("m", "same", false, "same"))
        fresh.restore("core draft")
        assertEquals("same", fresh.state.value.text)
        assertEquals("core draft", fresh.state.value.draftText)
        assertFalse(fresh.state.value.editing!!.changed)
        fresh.type("other")
        assertTrue(fresh.state.value.editing!!.changed)
        // A text too long for the saved state is not kept at all (a cut one would cut the message).
        val big = Composer()
        big.beginEdit("m", "x", "x")
        big.type("y".repeat(DraftRules.MAX_SAVED + 1))
        assertNull(big.savedEdit())
        // A refused send meanwhile goes back to the draft aside.
        val c = Composer()
        c.type("to send")
        val out = c.begin(SendAvailability.Allowed)
        assertNotNull(out)
        c.beginEdit("m", "src", "src")
        c.refused(text("mobile.refusal.other"))
        assertEquals("src", c.state.value.text)
        assertEquals("to send", c.state.value.draftText)
        c.cancelEdit()
        assertEquals("to send", c.state.value.text)
        assertEquals(text("mobile.refusal.other"), c.state.value.error)
    }

    @Test
    fun theCoresDraftIsNeverTheEditedTextAndLeavingTheRoomKeepsAChangedEdit() = runBlocking<Unit> {
        val s = RoomSession(
            OpenRoom("S", "R"),
            CoroutineScope(scope.coroutineContext + SupervisorJob()),
            scope,
            { room.observer = it; room },
            { ZoneId.of("UTC") },
            { posted += it },
            {},
            composer,
            10,
        )
        s.start { true }
        s.phase.await("open") { it == RoomPhase.Open }
        room.publish(timeline(message("m", 1, me = true)))
        composer.type("draft")
        waitUntil("draft set") { room.drafts.lastOrNull() == "draft" }
        room.sourceAnswer = { "message text" }
        s.actions.beginEdit("m")
        composer.state.await("editing") { it.editing != null }
        composer.type("message text edited")
        s.screen(true)
        s.screen(false)
        delay(100)
        assertTrue("the edited text never goes to the core: ${room.drafts.size}", room.drafts.none { it.startsWith("message text") })
        // A quote chosen while editing waits with the draft.
        assertTrue(composer.addQuote(QuoteDraft("q", "bob", "x")))
        assertTrue(composer.state.value.quotes.isEmpty())
        assertEquals(listOf("q"), composer.state.value.draftQuotes.map { it.id })
        // An answer after the room was left says nothing in another room.
        val late = CompletableDeferred<Unit>()
        room.reactAnswer = { _, _, _ -> late.await(); throw FfiException.Refused(Refusal.NOT_ALLOWED) }
        s.actions.tapChip("m", chip(":x:", "❌"))
        waitUntil("asked") { room.calls.any { it.startsWith("react:") } }
        s.close()
        late.complete(Unit)
        delay(100)
        assertTrue(posted.isEmpty())
        // Left without the question (a link, a notification): the changed edit waits in the composer.
        assertNotNull("a changed edit is kept", composer.state.value.editing)
        assertEquals("message text edited", composer.state.value.text)
        assertEquals("draft", composer.state.value.draftText)
        assertEquals("draft", room.drafts.last())
        // Nothing starts once left.
        s.actions.openWho("m")
        assertEquals(WhoState.Closed, s.actions.who.value)
    }

    // Delete

    @Test
    fun aDeleteIsAskedShowsBusyAndARefusalStaysInPlace() = runBlocking<Unit> {
        val gate = CompletableDeferred<Unit>()
        room.deleteAnswer = { gate.await(); throw FfiException.Refused(Refusal.NOT_ALLOWED) }
        val a = actions()
        a.askDelete("m")
        assertEquals(DeleteState("m", fromEdit = false), a.delete.value)
        assertTrue("nothing deleted before the answer", room.calls.none { it.startsWith("delete:") })
        a.confirmDelete()
        assertTrue(a.delete.value!!.busy)
        a.confirmDelete()
        a.dismissDelete()
        assertNotNull("no dismiss while busy", a.delete.value)
        gate.complete(Unit)
        a.delete.await("refused") { it?.busy == false }
        assertEquals(text("admin.not_allowed"), a.delete.value!!.error)
        assertEquals(1, room.calls.count { it == "delete:m" })
        // Again: deleted, the question goes.
        room.deleteAnswer = {}
        a.confirmDelete()
        a.delete.await("done") { it == null }
        a.askDelete("m")
        a.dismissDelete()
        assertNull(a.delete.value)
    }

    @Test
    fun aDeleteThatFailedKeepsTheQuestionWithWhatIsKnown() = runBlocking<Unit> {
        val a = actions()
        a.askDelete("m")
        for ((e, sentence) in failures) {
            room.deleteAnswer = { throw e }
            a.confirmDelete()
            assertEquals("$e", DeleteState("m", false, error = text(sentence)), a.delete.await("answered") { it?.busy == false })
        }
        assertTrue(posted.isEmpty())
    }

    /** The first try happened after all: "Retry" ends the question and an edit of the message. */
    @Test
    fun aDeleteOfAMessageThatIsGoneEndsTheQuestion() = runBlocking<Unit> {
        val a = actions()
        composer.type("draft")
        a.beginEdit("m")
        composer.state.await("editing") { it.editing != null }
        a.askDelete("m")
        room.deleteAnswer = { throw FfiException.Timeout() }
        a.confirmDelete()
        a.delete.await("not known") { it?.error == text("mobile.action.maybe_done") }
        assertNotNull(composer.state.value.editing)
        room.deleteAnswer = { throw FfiException.Refused(Refusal.MESSAGE_GONE) }
        a.confirmDelete()
        a.delete.await("done") { it == null }
        waitUntil("said") { posted.isNotEmpty() }
        assertEquals(listOf(text("mobile.refusal.message_gone")), posted.toList())
        assertNull(composer.state.value.editing)
        assertEquals("draft", composer.state.value.text)
    }

    /** The first try happened after all: the same text again is taken, and the edit ends. */
    @Test
    fun anEditSavedAgainAfterALostAnswerEnds() = runBlocking<Unit> {
        val a = actions()
        composer.type("draft")
        a.beginEdit("m")
        composer.state.await("editing") { it.editing != null }
        composer.type("new text")
        room.editAnswer = { _, _ -> throw FfiException.Network("cut") }
        a.save()
        composer.state.await("not known") { it.error == text("mobile.action.maybe_done") }
        assertTrue(composer.state.value.canSend)
        room.editAnswer = { _, _ -> }
        a.save()
        composer.state.await("left") { it.editing == null }
        assertEquals(2, room.calls.count { it == "edit:m|new text" })
        assertEquals("draft", composer.state.value.text)
        assertNull(composer.state.value.error)
    }

    /**
     * A save names what the edit began with; changed elsewhere meanwhile, the sentence stands and the
     * text stays, and every save from then on replaces what is there, also after one that failed.
     */
    @Test
    fun anEditChangedElsewhereIsSaidOnceAndThenReplaced() = runBlocking<Unit> {
        val a = actions()
        room.sourceAnswer = { "source" }
        a.beginEdit("m")
        composer.state.await("editing") { it.editing != null }
        composer.type("mine")
        room.editAnswer = { _, _ -> throw FfiException.Refused(Refusal.NOT_ALLOWED) }
        a.save()
        composer.state.await("refused") { it.error == text("admin.not_allowed") }
        room.editAnswer = { _, _ -> throw FfiException.Refused(Refusal.CHANGED_MEANWHILE) }
        a.save()
        composer.state.await("changed elsewhere") { it.error == text("mobile.composer.edit_changed") }
        val s = composer.state.value
        assertEquals("mine", s.text)
        assertTrue(s.canSend && s.editing!!.changed)
        assertEquals("nothing to compare with after a restart either", SavedEdit("m", "mine", true, "source"), composer.savedEdit())
        room.editAnswer = { _, _ -> throw FfiException.Timeout() }
        a.save()
        composer.state.await("not known") { it.error == text("mobile.action.maybe_done") }
        room.editAnswer = { _, _ -> }
        a.save()
        composer.state.await("saved") { it.editing == null }
        assertEquals(listOf("source", "source", null, null), room.bases.toList())
        // The next edit names its own.
        room.sourceAnswer = { "of now" }
        a.editAgain("m")
        a.save()
        composer.state.await("saved again") { it.editing == null }
        assertEquals("of now", room.bases.last())
    }

    /** Kept while another edit begins on another thread: the base is always the kept message's. */
    @Test
    fun aSavedEditHasTheBaseOfItsMessage() {
        val c = Composer()
        c.beginEdit("0", "0", "0")
        val begins = thread {
            repeat(200_000) { i -> (i % 2).toString().let { c.beginEdit(it, it, it) } }
        }
        while (begins.isAlive) {
            val saved = c.savedEdit()!!
            assertEquals(saved.id, saved.base)
        }
        begins.join()
    }

    /** "Edit" of the message being edited gives its text of now, but what was typed is of the one before. */
    @Test
    fun editChosenAgainKeepsWhatTheEditBeganWith() {
        val c = restedComposer()
        c.beginEdit("m", "first", "first")
        c.type("typed")
        c.beginEdit("m", "second", "second")
        assertEquals("first", c.beginSave()!!.base)
        val other = restedComposer()
        other.beginEdit("m", "first", "first")
        other.beginEdit("n", "second", "second")
        assertEquals("second", other.beginSave()!!.base)
    }

    /**
     * With its base a restored edit is compared as before. Without one (an older state) an unchanged text is
     * the base; a changed one replaces what is there, and the field says so.
     */
    @Test
    fun aRestoredEditKeepsItsBaseWhereBothFit() {
        fun saved(source: String, typed: String): SavedEdit = restedComposer().run {
            beginEdit("m", source, "start")
            type(typed)
            savedEdit()!!
        }
        val c = restedComposer()
        c.restoreEdit(saved("source", "typed"))
        assertTrue(c.state.value.editing!!.changed)
        c.type("source")
        assertFalse("back to the source", c.state.value.editing!!.changed)
        c.type("typed")
        assertEquals("source", c.beginSave()!!.base)
        // Of the text of the message, whatever the state says.
        val other = restedComposer()
        other.restoreEdit(SavedEdit("m", "typed", false, "start", base = "source"))
        assertTrue(other.state.value.editing!!.changed)
        for (changed in listOf(true, false)) {
            val old = restedComposer()
            old.restoreEdit(SavedEdit("m", "typed", changed, "start"))
            assertEquals(changed, old.state.value.editing!!.changed)
            assertEquals(if (changed) text("mobile.composer.edit_changed") else null, old.state.value.error)
            assertEquals(if (changed) null else "typed", old.beginSave()!!.base)
        }
        // The bound is of both together.
        val half = DraftRules.MAX_SAVED / 2
        val fits = saved("s".repeat(half), "t".repeat(DraftRules.MAX_SAVED - half))
        assertEquals(half, fits.base?.length)
        val over = saved("s".repeat(half + 1), "t".repeat(DraftRules.MAX_SAVED - half))
        assertNull(over.base)
        assertEquals(DraftRules.MAX_SAVED - half, over.text.length)
        assertTrue(over.changed)
        val out = restedComposer().run { beginEdit("m", "source", "start"); beginSave()!! }
        assertFalse("no text in toString", "source" in out.toString() || "source" in saved("source", "typed").toString())
    }

    // The link and the clipboard

    @Test
    fun theLinkIsTheFacadesAndARefusalSaysWhy() = runBlocking<Unit> {
        val a = actions()
        assertEquals("https://chat.example.com/channel/room?msg=m", a.link("m"))
        room.linkAnswer = { throw FfiException.Refused(Refusal.ENCRYPTED) }
        assertNull(a.link("m"))
        assertEquals(text("mobile.refusal.encrypted"), posted.single())
        // A read changes nothing: a lost answer says only what failed.
        posted.clear()
        room.linkAnswer = { throw FfiException.Network("cut") }
        assertNull(a.link("m"))
        assertEquals(text("errors.network"), posted.single())
        // A link at the facade's 8 KiB bound comes whole.
        val long = "https://chat.example.com/channel/room?msg=" + "a".repeat(8 * 1024)
        room.linkAnswer = { long }
        assertEquals(long, a.link("m"))
        // Left: nothing.
        assertNull(actions(handle = { null }).link("m"))
    }

    @Test
    fun theAppConfirmsACopyOnlyBelowAndroid13() {
        assertNull(ClipboardRules.confirmation(33, link = false))
        assertNull(ClipboardRules.confirmation(35, link = true))
        assertEquals(text("room_timeline.copied"), ClipboardRules.confirmation(32, link = false))
        assertEquals(text("room_timeline.link_copied"), ClipboardRules.confirmation(26, link = true))
        assertResolvable(text("room_timeline.copied"))
        assertResolvable(text("room_timeline.link_copied"))
    }

    @Test
    fun aCopyTheClipboardRefusesIsSaid() {
        var taken = 0
        assertNull(ClipboardRules.refused { taken++ })
        assertEquals(1, taken)
        val said = ClipboardRules.refused { throw RuntimeException("too large") }
        assertEquals(text("room_timeline.action_failed", "action" to text("room_timeline.act_copy_text")), said)
        assertResolvable(said!!)
        // Leaving the room meanwhile is no refusal.
        assertThrows(CancellationException::class.java) { ClipboardRules.refused { throw CancellationException("left") } }
    }

    @Test
    fun aCopyOfACutTextSaysItCopiedTheBeginningOnEveryVersion() {
        // The system's own confirmation on 13+ does not say that only the beginning was copied.
        for (sdk in listOf(26, 32, 33, 35)) {
            assertEquals(text("room_timeline.copied_beginning"), ClipboardRules.confirmation(sdk, link = false, cut = true))
        }
        assertNull(ClipboardRules.confirmation(33, link = false, cut = false))
        assertEquals(text("room_timeline.copied"), ClipboardRules.confirmation(32, link = false, cut = false))
        assertResolvable(text("room_timeline.copied_beginning"))
        // Which bodies count as cut: only a text the core cut.
        assertTrue(ClipboardRules.cut(cutRich(block(BlockKind.Paragraph, 0, span("start")))))
        assertFalse(ClipboardRules.cut(plain("whole")))
        assertFalse(ClipboardRules.cut(MessageBody.Encrypted(EncryptedReason.LOCKED)))
    }

    // Sentences

    @Test
    fun eachNewRefusalHasItsSentenceAndTheScreensWordsAreGenerated() {
        assertEquals(text("mobile.refusal.message_gone"), ErrorText.refusal(Refusal.MESSAGE_GONE, null))
        assertEquals(text("mobile.refusal.not_sent"), ErrorText.refusal(Refusal.NOT_SENT, null))
        assertEquals(text("mobile.refusal.encrypted"), ErrorText.refusal(Refusal.ENCRYPTED, null))
        assertEquals(text("mobile.refusal.unknown_emoji"), ErrorText.refusal(Refusal.UNKNOWN_EMOJI, null))
        assertTrue(ActionText.gone(FfiException.Refused(Refusal.MESSAGE_GONE)))
        assertFalse(ActionText.gone(FfiException.Refused(Refusal.NOT_SENT)))
        assertEquals(text("mobile.room.closed_gone"), ActionText.of(FfiException.UnknownRoom(), null))
        assertEquals(text("mobile.error.server_generic"), ActionText.of(FfiException.Server("the server failed (HTTP 502)"), null))
        // What only reads says what failed; "nothing was changed" is of a write.
        assertEquals(text("errors.network"), ActionText.of(FfiException.Network("cut"), null))
        assertEquals(text("mobile.invite.not_connected"), ActionText.of(FfiException.NotConnected(), null))
        assertResolvable(text("mobile.action.maybe_done"))
        assertResolvable(text("mobile.action.maybe_unread"))
        assertResolvable(text("mobile.admin.not_connected"))
        for (key in listOf(
            "room_timeline.act_react", "room_timeline.act_reactions", "room_timeline.delete_title",
            "room_timeline.delete_body", "room_timeline.delete_confirm", "room_timeline.cancel",
            "room_timeline.reactions_title", "room_timeline.reactions_empty", "room_composer.editing",
            "room_composer.save", "room_composer.delete.title", "room_composer.delete.body",
            "room_composer.delete.confirm", "admin.unsaved_title", "account.revert",
            "mobile.composer.unsaved_edit", "mobile.composer.keep_editing", "mobile.composer.cancel_edit",
            "mobile.composer.quote_loading", "mobile.room.remove_reaction", "mobile.room.add_this_reaction",
            "room_composer.edit_failed", "room_timeline.delete_failed",
        )) {
            assertResolvable(text(key))
        }
        assertResolvable(text("mobile.room.quick_reaction", "emoji" to "👍"))
        assertResolvable(text("mobile.room.quick_reaction_given", "emoji" to "👍"))
    }

    @Test
    fun theBarSaysTheStartOfTheEditedTextBoundedHoweverLong() {
        assertEquals("first", EditRules.excerpt("\n  \nfirst\nsecond"))
        assertEquals("x".repeat(ReplyRules.EXCERPT) + "…", EditRules.excerpt("x".repeat(300_000)))
        assertEquals("", EditRules.excerpt(""))
        // A line of white space as long as the bound: nothing to show, nothing read past it.
        assertEquals("", EditRules.excerpt(" ".repeat(10_000) + "late"))
    }

    // Fix round

    @Test
    fun whoReactedKeysStayUniqueWhenAReactionListsAUserTwice() {
        val carol = Reactor("carol", "Carol", "https://chat.example.com/avatar/carol")
        val who = WhoReacted(
            listOf(
                ReactionUsers(":+1:", "👍", null, 3u, false, listOf(carol, carol, carol), 2u),
                ReactionUsers(":tada:", "🎉", null, 2u, false, listOf(carol, carol), 0u),
            ),
            1u,
        )
        val keys = WhoRules.keys(who)
        assertEquals(keys.size, keys.toSet().size)
        assertEquals(listOf("r0", "u0/0", "u0/1", "u0/2", "m0", "r1", "u1/0", "u1/1", "more"), keys)
    }

    @Test
    fun aCancelledSavesLateAnswerLeavesTheNextEditOfTheSameMessageAlone() = runBlocking<Unit> {
        val a = actions()
        val first = CompletableDeferred<Unit>()
        room.editAnswer = { _, text -> if (text == "first") first.await() else throw FfiException.Network("down") }
        composer.type("draft")
        a.beginEdit("m")
        composer.state.await("editing") { it.editing != null }
        composer.type("first")
        a.save()
        composer.state.await("saving") { it.editing?.saving == true }
        assertFalse("a save under way is not unsaved", a.holdLeave())
        // The edit ended meanwhile (the bar's cancel is disabled now; the composer still allows it).
        composer.cancelEdit()
        a.editAgain("m")
        composer.type("second")
        first.complete(Unit)
        // The first save's answer came, and its coroutine (the composer told) ended.
        waitUntil("the first save answered") { "edit answered:m|first" in room.calls && appJob.children.none() }
        assertEquals("second", composer.state.value.text)
        assertNotNull("the late answer does not end the new edit", composer.state.value.editing)
        // A refusal of the old save does not land on the new edit either; its own does.
        a.save()
        composer.state.await("refused") { it.error == text("mobile.action.maybe_done") }
        assertEquals("second", composer.state.value.text)
    }

    @Test
    fun lookingUpIsNeverLostToATypingField() {
        val stop = java.util.concurrent.atomic.AtomicBoolean(false)
        val typist = Thread {
            var i = 0
            while (!stop.get()) composer.type(if (i++ % 2 == 0) "a" else "b")
        }
        typist.start()
        try {
            val end = System.nanoTime() + 2_000_000_000L
            var on = false
            while (System.nanoTime() < end) {
                assertEquals("the last write stays", on, composer.state.value.lookingUp)
                on = !on
                composer.lookingUp(on)
            }
        } finally {
            stop.set(true)
            typist.join()
        }
    }

    @Test
    fun anEditSavedJustBeforeLeavingTheRoomEndsWithItsAnswer() = runBlocking<Unit> {
        val s = RoomSession(
            OpenRoom("S", "R"),
            CoroutineScope(scope.coroutineContext + SupervisorJob()),
            appScope,
            { room.observer = it; room },
            { ZoneId.of("UTC") },
            { posted += it },
            {},
            composer,
            10,
        )
        s.start { true }
        s.phase.await("open") { it == RoomPhase.Open }
        room.publish(timeline(message("m", 1, me = true)))
        composer.type("draft")
        val answer = CompletableDeferred<Unit>()
        room.editAnswer = { _, _ -> answer.await() }
        room.sourceAnswer = { "message text" }
        s.actions.beginEdit("m")
        composer.state.await("editing") { it.editing != null }
        composer.type("message text edited")
        s.actions.save()
        composer.state.await("saving") { it.editing?.saving == true }
        // Back at once: no question while saving, and the room's session ends.
        assertFalse(s.actions.holdLeave())
        s.close()
        answer.complete(Unit)
        // The facade saved it: the edit ends in the room's composer and the draft comes back.
        val after = composer.state.await("the edit ended") { it.editing == null }
        assertEquals("draft", after.text)
        assertNull(after.error)
        assertTrue(posted.isEmpty())
    }
}
