package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.WAIT_MS
import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.PresenceStatus
import io.github.sokolcloud.rustket.ffi.RoomKind
import io.github.sokolcloud.rustket.ffi.SuggestIcon
import io.github.sokolcloud.rustket.ffi.SuggestKind
import io.github.sokolcloud.rustket.ffi.Suggestion
import io.github.sokolcloud.rustket.ffi.Suggestions
import io.github.sokolcloud.rustket.ffi.TextEdit
import io.github.sokolcloud.rustket.waitUntil
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicInteger
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.takeWhile
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** The list of suggestions above the composer: when it is asked, what is shown, a tap, Back. */
class SuggestTest {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val room = FakeRoom()
    private val composer = restedComposer()
    private val applied = CopyOnWriteArrayList<String>()

    /** `apply_suggestion` as the facade's rule for these tests' plain texts. */
    private val calls = object : SuggestCalls {
        override fun apply(text: String, start: UInt, end: UInt, insert: String): TextEdit {
            applied += "$text|$start|$end|$insert"
            val out = text.substring(0, start.toInt()) + insert + " " + text.substring(end.toInt())
            return TextEdit(out, (start.toInt() + insert.length + 1).toUInt())
        }

        override fun delayMs(): Long = delayMs
    }

    private var delayMs = 250L

    @After
    fun stop() = scope.cancel()

    private fun suggester(
        handle: () -> RoomHandle? = { room },
        pause: suspend (Long) -> Unit = { delay(it) },
    ) = Suggester(scope, handle, composer, calls, {}, pause)

    private fun item(insert: String, title: String = insert, icon: SuggestIcon = SuggestIcon.User("", PresenceStatus.ONLINE)) =
        Suggestion(insert, title, null, null, null, icon)

    private fun answer(
        text: String,
        vararg inserts: String,
        kind: SuggestKind = SuggestKind.USER,
        pending: Boolean = false,
    ) = Suggestions(kind, 0u, text.length.toUInt(), inserts.map { item(it) }, pending)

    /** Types [text] into the field with the cursor at its end, as the screen reports it. */
    private fun Suggester.typed(text: String, focused: Boolean = true) {
        composer.type(text)
        field(text, text.length, text.length, focused, composer.state.value.version)
    }

    /** The value of this deferred; fails after [WAIT_MS]. */
    private suspend fun <T> CompletableDeferred<T>.within(what: String): T =
        withTimeoutOrNull(WAIT_MS) { await() } ?: throw AssertionError("timed out waiting for $what")

    private fun suggestCalls() = room.calls.filter { it.startsWith("suggest:") }

    @Test
    fun eachChangeOfTextOrCursorAsksAndNoneWithASelectionWithoutFocusOrEmpty() = runBlocking<Unit> {
        room.suggestAnswer = { text, _, _ -> answer(text, "@bob") }
        val s = suggester()
        s.typed("@b")
        s.list.await("list") { it?.text == "@b" }
        // A selection, a field without the focus, an empty text: nothing asked, no list.
        s.field("@b", 0, 2, true, 0)
        assertNull(s.list.value)
        s.typed("@bo", focused = false)
        assertNull(s.list.value)
        s.typed("")
        assertNull(s.list.value)
        // The focus back: asked for the field as it is. The cursor moved: asked again.
        s.field("@bo", 3, 3, true, composer.state.value.version)
        s.list.await("focused again") { it?.text == "@bo" }
        s.field("@bo", 1, 1, true, composer.state.value.version)
        s.list.await("cursor moved") { it?.cursor == 1 }
        // The same field reported again (a recomposition, the keyboard's composing region): nothing more.
        s.field("@bo", 1, 1, true, composer.state.value.version)
        s.typed("@bob")
        s.list.await("typed on") { it?.text == "@bob" }
        assertEquals(
            listOf("suggest:@b|2|false", "suggest:@bo|3|false", "suggest:@bo|1|false", "suggest:@bob|4|false"),
            suggestCalls(),
        )
    }

    @Test
    fun aChangeCancelsTheCallBeforeAndItsLateAnswerIsNotShown() = runBlocking<Unit> {
        val late = CompletableDeferred<Unit>()
        val newer = CompletableDeferred<Unit>()
        room.suggestAnswer = { text, _, _ ->
            if (text == "@a") {
                // The facade's answer comes all the same, after the change (no suspension that a
                // cancel could stop).
                while (!late.isCompleted) Thread.sleep(1)
                room.calls += "late answer, cancelled=${!currentCoroutineContext().isActive}"
            } else {
                newer.await()
            }
            answer(text, if (text == "@a") "@old" else "@new")
        }
        val s = suggester()
        s.typed("@a")
        waitUntil("first call") { "suggest:@a|2|false" in room.calls }
        s.typed("@ab")
        late.complete(Unit)
        waitUntil("late answer") { room.calls.any { it.startsWith("late answer") } }
        assertTrue("late answer, cancelled=true" in room.calls)
        // A window in which the late answer must not be shown.
        delay(150)
        assertNull(s.list.value)
        newer.complete(Unit)
        val shown = s.list.await("newer answer") { it?.text == "@ab" }
        assertEquals(listOf("@new"), shown!!.items.map { it.insert })
        // The newer call started only once the older one ended: one in flight.
        assertEquals(listOf("suggest:@a|2|false", "late answer, cancelled=true", "suggest:@ab|3|false"), room.calls.filter { it.startsWith("suggest") || it.startsWith("late") })
    }

    @Test
    fun aHeldKeyKeepsOneCallInFlightAndTheListNeverBlinks() = runBlocking<Unit> {
        val inFlight = AtomicInteger()
        val most = AtomicInteger()
        room.suggestAnswer = { text, _, _ ->
            most.accumulateAndGet(inFlight.incrementAndGet(), ::maxOf)
            try {
                // A call takes a moment to end, also when its caller was cancelled.
                withContext(NonCancellable) { delay(50) }
                answer(text, "@x")
            } finally {
                inFlight.decrementAndGet()
            }
        }
        val s = suggester()
        s.typed("@x")
        s.list.await("first list") { it != null }
        val seen = CopyOnWriteArrayList<SuggestList?>()
        val watch = scope.launch { s.list.takeWhile { it?.text != "@x" + "x".repeat(30) }.collect { seen += it } }
        repeat(30) {
            s.typed(composer.state.value.text + "x")
            Thread.sleep(33)
        }
        s.list.await("last list") { it?.text == "@x" + "x".repeat(30) }
        watch.join()
        assertTrue("never more than one call in flight: ${most.get()}", most.get() <= 1)
        assertFalse("the list never hid while typing on", seen.any { it == null })
    }

    @Test
    fun aPendingListIsAskedAgainFromTheServerAfterThePauseAndNotBefore() = runBlocking<Unit> {
        val paused = CompletableDeferred<Long>()
        val resume = CompletableDeferred<Unit>()
        room.suggestAnswer = { text, _, server -> if (server) answer(text, "@bob", "@bobby") else answer(text, "@bob", pending = true) }
        val s = suggester(pause = { ms ->
            paused.complete(ms)
            resume.await()
        })
        s.typed("@bo")
        val first = s.list.await("first pass") { it != null }!!
        assertTrue("shown at once, marked as loading", first.loading)
        assertEquals(listOf("@bob"), first.items.map { it.insert })
        assertEquals("the facade's pause", 250L, paused.within("pause"))
        // A window in which the server must not be asked: the pause has not ended.
        delay(100)
        assertEquals(listOf("suggest:@bo|3|false"), suggestCalls())
        resume.complete(Unit)
        val second = s.list.await("second pass") { it?.items?.size == 2 }!!
        assertFalse(second.loading)
        assertEquals(listOf("suggest:@bo|3|false", "suggest:@bo|3|true"), suggestCalls())
    }

    @Test
    fun theSecondPassComesAfterTheFacadesPause() = runBlocking<Unit> {
        delayMs = 300
        val at = CopyOnWriteArrayList<Long>()
        room.suggestAnswer = { text, _, server ->
            at += System.nanoTime() / 1_000_000
            answer(text, "@bob", pending = !server)
        }
        val s = suggester()
        s.typed("@bo")
        s.list.await("second pass") { it != null && !it.loading }
        assertEquals(2, at.size)
        assertTrue("waited ${at[1] - at[0]} ms", at[1] - at[0] >= 300)
    }

    @Test
    fun aChangeDuringThePauseCancelsTheSecondPass() = runBlocking<Unit> {
        val paused = CompletableDeferred<Unit>()
        val cancelled = CompletableDeferred<Unit>()
        room.suggestAnswer = { text, _, _ -> answer(text, "@bob", pending = text == "@bo") }
        val s = suggester(pause = {
            paused.complete(Unit)
            try {
                CompletableDeferred<Unit>().await()
            } catch (e: CancellationException) {
                cancelled.complete(Unit)
                throw e
            }
        })
        s.typed("@bo")
        paused.within("pause")
        s.typed("@bob")
        cancelled.within("pause cancelled")
        val now = s.list.await("the newer list") { it?.text == "@bob" }!!
        assertFalse(now.loading)
        assertFalse("suggest:@bo|3|true" in room.calls)
    }

    @Test
    fun eachFailureOfEachPass() = runBlocking<Unit> {
        // The first pass: a failure, a null and an empty answer show no list, also after one was shown.
        for (failure in listOf<suspend () -> Suggestions?>(
            { throw FfiException.NotSignedIn() },
            { throw FfiException.UnknownRoom() },
            { throw IllegalStateException("released") },
            { null },
            { Suggestions(SuggestKind.USER, 0u, 3u, emptyList(), false) },
        )) {
            room.suggestAnswer = { text, _, _ -> if (text == "@a") answer(text, "@ann") else failure() }
            val s = suggester()
            s.typed("@a")
            s.list.await("a list") { it != null }
            s.typed("@an")
            s.list.await("no list after the failure") { it == null }
            s.close()
        }
        // The second pass: NotConnected, CleartextNotAllowed and any other failure keep the first
        // list without its mark; UnknownRoom, NotSignedIn, null and empty end it.
        val keeps = listOf<suspend () -> Suggestions?>(
            { throw FfiException.NotConnected() },
            { throw FfiException.CleartextNotAllowed("x") },
            { throw FfiException.Network("x") },
            { throw FfiException.Server("x") },
            { throw IllegalStateException("released") },
        )
        val ends = listOf<suspend () -> Suggestions?>(
            { throw FfiException.UnknownRoom() },
            { throw FfiException.NotSignedIn() },
            { null },
            { Suggestions(SuggestKind.USER, 0u, 2u, emptyList(), false) },
        )
        for ((second, kept) in keeps.map { it to true } + ends.map { it to false }) {
            val passed = CompletableDeferred<Unit>()
            room.suggestAnswer = { text, _, server ->
                if (server) {
                    try {
                        second()
                    } finally {
                        passed.complete(Unit)
                    }
                } else {
                    answer(text, "@ann", pending = true)
                }
            }
            val s = suggester(pause = {})
            s.typed("@a")
            passed.within("second pass")
            if (kept) {
                val list = s.list.await("kept") { it != null && !it.loading }!!
                assertEquals(listOf("@ann"), list.items.map { it.insert })
            } else {
                s.list.await("ended") { it == null }
            }
            s.close()
        }
    }

    @Test
    fun aTapAppliesTheItemThroughTheFacadeAndTheComposer() = runBlocking<Unit> {
        room.suggestAnswer = { text, _, _ -> Suggestions(SuggestKind.USER, 3u, 5u, listOf(item("@bob")), false) }
        val s = suggester()
        s.typed("hi @b")
        val list = s.list.await("list") { it != null }!!
        val version = composer.state.value.version
        val edit = s.pick(list.items[0], list)
        assertNotNull(edit)
        assertEquals(listOf("hi @b|3|5|@bob"), applied.toList())
        // In the composer, with its cursor, on the field's version: the field takes it as it is.
        val c = composer.state.value
        assertEquals("hi @bob ", c.text)
        assertEquals(version, c.version)
        assertEquals(8 to 8, c.selection())
        assertEquals(TextEdit("hi @bob ", 8u), edit)
        assertNull(s.list.value)
        // The field reports the applied text: nothing is asked for it.
        s.field("hi @bob ", 8, 8, true, version)
        s.typed("hi @bob x")
        waitUntil("asked for the next change") { "suggest:hi @bob x|9|false" in room.calls }
        assertFalse(room.calls.any { it.startsWith("suggest:hi @bob |") })
    }

    @Test
    fun aTapOnAListNoLongerTheFieldsDoesNothing() = runBlocking<Unit> {
        val hold = CompletableDeferred<Unit>()
        room.suggestAnswer = { text, _, _ ->
            if (text == "@bo") hold.await()
            answer(text, "@bob")
        }
        val s = suggester()
        s.typed("@b")
        val list = s.list.await("list") { it != null }!!
        // Typed on: the list stays on screen until the newer answer, but it is not the field's.
        s.typed("@bo")
        waitUntil("newer call") { "suggest:@bo|3|false" in room.calls }
        assertEquals(list, s.list.value)
        assertNull(s.pick(list.items[0], list))
        assertEquals("@bo", composer.state.value.text)
        assertTrue(applied.isEmpty())
        hold.complete(Unit)
        val newer = s.list.await("newer") { it?.text == "@bo" }!!
        // The composer's text moved on without the field reporting it yet (a send took it).
        composer.type("@bo!")
        assertNull(s.pick(newer.items[0], newer))
        assertEquals("@bo!", composer.state.value.text)
        // An item that is not in the list.
        composer.type("@bo")
        assertNull(s.pick(item("@zed"), newer))
        assertTrue(applied.isEmpty())
    }

    @Test
    fun aTapWhileAnEditIsBeingSavedChangesNothing() = runBlocking<Unit> {
        room.suggestAnswer = { text, _, _ -> answer(text, "@bob") }
        val s = suggester()
        assertTrue(composer.beginEdit("m1", "old", "old"))
        s.typed("@b")
        val list = s.list.await("list") { it != null }!!
        assertNotNull(composer.beginSave())
        // The composer keeps the text as it went to the server: the field must not change either.
        assertNull(s.pick(list.items[0], list))
        assertEquals("@b", composer.state.value.text)
    }

    @Test
    fun backHidesTheListUntilTheTextOrTheCursorChanges() = runBlocking<Unit> {
        room.suggestAnswer = { text, _, _ -> answer(text, "@bob") }
        val s = suggester()
        assertFalse("nothing shown: Back does what it did before", s.dismiss())
        s.typed("@b")
        val list = s.list.await("list") { it != null }!!
        assertTrue(s.dismiss())
        assertNull(s.list.value)
        assertFalse(s.dismiss())
        // The focus going and coming back does not bring it back; nothing is asked (a window in
        // which a call, had one been started, reaches the fake and answers).
        val v = composer.state.value.version
        s.field("@b", 2, 2, false, v)
        s.field("@b", 2, 2, true, v)
        delay(100)
        assertNull(s.list.value)
        assertEquals(listOf("suggest:@b|2|false"), suggestCalls())
        assertNull(s.pick(list.items[0], list))
        // The cursor moves: asked again.
        s.field("@b", 1, 1, true, v)
        s.list.await("asked again") { it?.cursor == 1 }
        assertEquals(listOf("suggest:@b|2|false", "suggest:@b|1|false"), suggestCalls())
    }

    @Test
    fun aListOfCommandsIsNotShownWhileEditingOrQuoting() = runBlocking<Unit> {
        room.suggestAnswer = { text, _, _ -> answer(text, "/topic", kind = if (text.startsWith("/")) SuggestKind.COMMAND else SuggestKind.USER) }
        val s = suggester()
        s.typed("/to")
        val commands = s.list.await("commands") { it != null }!!
        assertEquals(commands, SuggestRules.shown(commands, composer.state.value))
        // A quote chosen: no commands (a command with quotes is not run); the field's other lists are shown.
        composer.addQuote(QuoteDraft("q1", "bob", "hi"))
        assertNull(SuggestRules.shown(commands, composer.state.value))
        assertNull(s.pick(commands.items[0], commands))
        val people = SuggestList("@b", 2, 0, SuggestKind.USER, 0u, 2u, listOf(item("@bob")), false)
        assertEquals(people, SuggestRules.shown(people, composer.state.value))
        composer.removeQuote("q1")
        assertEquals(commands, SuggestRules.shown(commands, composer.state.value))
        // A message edited: no commands either.
        composer.beginEdit("m1", "/to", "old")
        assertNull(SuggestRules.shown(commands, composer.state.value))
        assertEquals(people, SuggestRules.shown(people, composer.state.value))
        assertTrue(applied.isEmpty())
    }

    @Test
    fun aCommandsTextsByKey() {
        val known = Suggestion("/gimme", "/gimme", null, "your_message_optional", "Slash_Gimme_Description", SuggestIcon.Command)
        val row = SuggestRules.row(known)
        assertEquals("/gimme", row.title)
        assertEquals(text("room_composer.cmd.your_message_optional"), row.hint)
        assertNull(row.subtitle)
        assertEquals(text("room_composer.cmd.Slash_Gimme_Description"), row.subtitleText)
        assertResolvable(row.hint!!)
        assertResolvable(row.subtitleText!!)
        // A key the app's strings do not have: nothing, never the key itself.
        val unknown = SuggestRules.row(Suggestion("/x", "/x", null, "Some_App_Hint", "Some_App_Description", SuggestIcon.Command))
        assertEquals(SuggestRow("/x", null, null, null), unknown)
        // Prose comes in the title and the subtitle, shown as they are.
        val prose = SuggestRules.row(Suggestion("/deploy", "/deploy <env>", "Deploys the app", null, null, SuggestIcon.Command))
        assertEquals(SuggestRow("/deploy <env>", null, "Deploys the app", null), prose)
        // @all and @here: the app's own hint.
        assertEquals(text("room_composer.ac.all_hint"), SuggestRules.row(item("@all", icon = SuggestIcon.Broad)).subtitleText)
        assertEquals(text("room_composer.ac.here_hint"), SuggestRules.row(item("@here", icon = SuggestIcon.Broad)).subtitleText)
        SuggestKind.entries.forEach { assertResolvable(SuggestRules.title(it)) }
    }

    @Test
    fun nothingTheUserTypedOrIsSuggestedInToString() = runBlocking<Unit> {
        room.suggestAnswer = { text, _, _ -> Suggestions(SuggestKind.USER, 0u, 6u, listOf(Suggestion("@secret", "Secret Name", "@secret", null, null, SuggestIcon.Broad)), false) }
        val s = suggester()
        s.typed("@secrx")
        val list = s.list.await("list") { it != null }!!
        val row = SuggestRules.row(list.items[0])
        for (shown in listOf(list.toString(), row.toString())) {
            for (word in listOf("secr", "Secret")) assertFalse(shown, shown.contains(word))
        }
    }

    @Test
    fun theListsHeight() {
        fun titled(dp: Int) = SuggestHeight(dp, title = true)
        fun rows(dp: Int) = SuggestHeight(dp, title = false)
        val free = 10_000
        // Five rows at most, 40 % of the window above the keyboard, at least two rows.
        assertEquals(titled(32 + 5 * 48), SuggestRules.height(1000, free, 1f))
        assertEquals(titled(200), SuggestRules.height(500, free, 1f))
        assertEquals(titled(32 + 2 * 48), SuggestRules.height(200, free, 1f))
        // Font scale 1.5: taller rows (the text grows, the padding does not), the same rule.
        assertEquals(titled(32 + 5 * 66), SuggestRules.height(2000, free, 1.5f))
        assertEquals(titled(32 + 2 * 66), SuggestRules.height(300, free, 1.5f))
        assertEquals(titled(320), SuggestRules.height(800, free, 1.5f))
        // At 2.0 the title's line grows too.
        assertEquals(titled(40 + 5 * 84), SuggestRules.height(2000, free, 2f))
        // Never more than the space free above the composer (up to the status bar): a portrait
        // phone with the keyboard up keeps its 40 %; the walk's landscape window (about 149 dp
        // above the keyboard, 84 dp from the composer's top to the status bar) the title and one row.
        assertEquals(titled(200), SuggestRules.height(500, 400, 1f))
        assertEquals(titled(84), SuggestRules.height(149, 84, 1f))
        assertEquals(titled(32 + 48), SuggestRules.height(149, 32 + 48, 1f))
        // The title leaves no row there (landscape with the keyboard and its bar): the rows alone.
        assertEquals(rows(32 + 47), SuggestRules.height(149, 32 + 47, 1f))
        assertEquals(rows(48), SuggestRules.height(120, 48, 1f))
        assertEquals(rows(84), SuggestRules.height(149, 84, 1.5f))
        // Not even one row: no list (a split-screen window lower than that).
        assertNull(SuggestRules.height(120, 47, 1f))
        assertNull(SuggestRules.height(149, 65, 1.5f))
        assertNull(SuggestRules.height(149, 0, 1f))
        // At 1.5 the title is there as soon as it and one row really fit.
        assertEquals(titled(32 + 66), SuggestRules.height(149, 32 + 66, 1.5f))
        assertEquals(rows(32 + 65), SuggestRules.height(149, 32 + 65, 1.5f))
    }

    @Test
    fun theArrowKeysChooseARowAndStayAtTheEnds() {
        fun walk(vararg keys: SuggestKey) = keys.fold(null as Int?) { at, k -> SuggestRules.move(at, 3, k) }
        val (up, down) = SuggestKey.UP to SuggestKey.DOWN
        assertNull(walk(up))
        assertEquals(0, walk(down))
        assertEquals(1, walk(down, down))
        assertEquals(2, walk(down, down, down, down))
        assertEquals(0, walk(down, down, up, up))
        assertNull(SuggestRules.move(1, 0, down))
        // Fewer rows than before.
        assertEquals(1, SuggestRules.move(7, 2, down))
    }

    @Test
    fun aRowSaysWhatItsIconShows() {
        assertEquals(text("status_menu.busy"), SuggestRules.iconText(SuggestIcon.User("", PresenceStatus.BUSY)))
        assertEquals(text("admin.rooms.t_private"), SuggestRules.iconText(SuggestIcon.Room(RoomKind.Private, "")))
        for (icon in listOf(SuggestIcon.Broad, SuggestIcon.Command, SuggestIcon.Emoji("x"))) assertNull(SuggestRules.iconText(icon))
        assertEquals("Alice, alice, Busy", SuggestRules.spoken("Alice", "alice", "Busy"))
        assertEquals("general, Channel", SuggestRules.spoken("general", null, "Channel"))
        assertEquals("/me", SuggestRules.spoken("/me", null, null))
        assertResolvable(SuggestRules.counted("People", 5))
        assertEquals("5", (SuggestRules.counted("People", 5).args.single { it.name == "count" }.value as io.github.sokolcloud.rustket.ffi.TextValue.Text).value)
    }

    @Test
    fun aClosedSuggesterAsksNothing() = runBlocking<Unit> {
        room.suggestAnswer = { text, _, _ -> answer(text, "@bob") }
        val s = suggester()
        s.typed("@b")
        s.list.await("list") { it != null }
        s.close()
        assertNull(s.list.value)
        s.typed("@bo")
        // A window in which nothing may be asked.
        delay(100)
        assertNull(s.list.value)
        assertEquals(listOf("suggest:@b|2|false"), suggestCalls())
    }
}
