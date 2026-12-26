package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.BlockKind
import io.github.sokolcloud.rustket.ffi.Delivery
import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.MessageBody
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.SendAvailability
import io.github.sokolcloud.rustket.ffi.TimelineSnapshot
import io.github.sokolcloud.rustket.waitUntil
import java.time.ZoneId
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** A reply with a quote: what may be quoted, the quote bar's state, what a send passes on, refusals. */
class RoomReplyTest {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val posted = CopyOnWriteArrayList<LocalizedText>()
    private val room = FakeRoom()

    @After
    fun stop() = scope.cancel()

    private fun opened(composer: Composer = Composer()): RoomSession {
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
            me = { "alice" },
        )
        s.start { true }
        runBlocking { s.phase.await("open") { it == RoomPhase.Open } }
        return s
    }

    private fun quote(id: String, ts: Long? = null) = QuoteDraft(id, "bob", "text $id", ts)

    @Test
    fun theQuoteBarShowsTheAuthorAndTheStartOfTheText() {
        val long = "x".repeat(200)
        val row = message("m", 1, body = rich(block(BlockKind.Paragraph, 0), block(BlockKind.Paragraph, 0, span(long))))
        val draft = ReplyRules.draft(row, MessageModels.of(row, null))
        assertEquals("m", draft.id)
        assertEquals("bob", draft.author)
        assertEquals("when it was sent", 1L, draft.tsMs)
        assertEquals("x".repeat(ReplyRules.EXCERPT) + "…", draft.excerpt)
        // A picture without text: its name.
        val pic = message(
            "p",
            2,
            body = rich(),
            attachments = listOf(AttachmentFixtures.image(name = "cat.png")),
        )
        assertEquals("cat.png", ReplyRules.draft(pic, MessageModels.of(pic, null)).excerpt)
        // The user's text never shows through toString.
        assertFalse(draft.toString().contains("xxx"))
    }

    @Test
    fun aQuoteIsSetOnceCancelledAndKeptAcrossARestore() {
        val c = Composer()
        c.addQuote(quote("a"))
        c.addQuote(quote("b"))
        c.addQuote(quote("a"))
        assertEquals(listOf("a", "b"), c.state.value.quotes.map { it.id })
        c.removeQuote("a")
        assertEquals(listOf("b"), c.state.value.quotes.map { it.id })
        c.removeQuote("b")
        assertTrue(c.state.value.quotes.isEmpty())
        // After the process died: the saved quotes come back, unless some were chosen meanwhile.
        val saved = DraftRules.quotesForSavedState(listOf(quote("a", 5), quote("b")))
        val back = DraftRules.quotesFromSavedState(
            saved.map { it.id }.toTypedArray(),
            saved.map { it.author }.toTypedArray(),
            saved.map { it.excerpt }.toTypedArray(),
            DraftRules.quoteTimesForSavedState(saved),
        )
        assertEquals(saved, back)
        val fresh = Composer()
        fresh.restoreQuotes(back)
        assertEquals(listOf("a", "b"), fresh.state.value.quotes.map { it.id })
        val chosen = Composer()
        chosen.addQuote(quote("c"))
        chosen.restoreQuotes(back)
        assertEquals(listOf("c"), chosen.state.value.quotes.map { it.id })
        // A damaged state restores nothing; the saved state keeps a bounded number.
        assertTrue(DraftRules.quotesFromSavedState(arrayOf("a"), arrayOf(), arrayOf("x"), longArrayOf(1)).isEmpty())
        assertEquals(DraftRules.MAX_SAVED_QUOTES, DraftRules.quotesForSavedState((1..50).map { quote("q$it") }).size)
    }

    @Test
    fun theTimesOfTheQuotesComeBackAfterAProcessDeath() {
        val quotes = listOf(quote("a", 5), quote("b"), quote("c", 0))
        val times = DraftRules.quoteTimesForSavedState(quotes)
        fun back(times: LongArray?) = DraftRules.quotesFromSavedState(
            quotes.map { it.id }.toTypedArray(),
            quotes.map { it.author }.toTypedArray(),
            quotes.map { it.excerpt }.toTypedArray(),
            times,
        )
        assertEquals(quotes, back(times))
        // A state saved without them, or one whose list does not match: the quotes, no time known.
        val unknown = quotes.map { it.copy(tsMs = null) }
        for (other in listOf(null, longArrayOf(), longArrayOf(5), times + 7L)) assertEquals(unknown, back(other))
        // The activity keeps them with the quotes' other parts, for the room and the thread alike.
        val path = "src/main/kotlin/io/github/sokolcloud/rustket/MainActivity.kt"
        val file = listOf(java.io.File(path), java.io.File("app/$path")).first { it.isFile }
        val activity = SourceGuard.stripComments(file.readText())
        assertTrue(activity.contains("outState.putLongArray(\"\$prefix\$QUOTE_TIMES\", DraftRules.quoteTimesForSavedState(quotes))"))
        assertTrue(activity.contains("state.getLongArray(\"\$prefix\$QUOTE_TIMES\"),"))
    }

    @Test
    fun aSendPassesTheQuotesOnceAndTheyGoWithTheMessage() = runBlocking<Unit> {
        val c = Composer()
        val s = opened(c)
        c.addQuote(quote("q1"))
        c.addQuote(quote("q2"))
        c.type("answer")
        val answer = CompletableDeferred<Unit>()
        room.sendAnswer = { runBlocking { answer.await() }; "id" }
        s.send(c, SendAvailability.Allowed)
        // Taken out with the text at once: a quote chosen now belongs to the next message.
        assertTrue(c.state.value.quotes.isEmpty())
        s.send(c, SendAvailability.Allowed)
        answer.complete(Unit)
        c.state.await("sent") { !it.sending }
        assertEquals(listOf("send:answer|quoting:q1,q2"), room.calls.filter { it.startsWith("send") })
        assertTrue(c.state.value.quotes.isEmpty())
        // Without a quote: nothing quoted.
        c.type("plain")
        s.send(c, SendAvailability.Allowed)
        c.state.await("sent") { !it.sending && it.text.isEmpty() }
        waitUntil("sent") { "send:plain" in room.calls }
    }

    @Test
    fun aRefusedSendKeepsItsQuotesBeforeThoseChosenSince() = runBlocking<Unit> {
        val c = Composer()
        val s = opened(c)
        room.publish(timeline(message("q1", 1)))
        c.addQuote(quote("q1"))
        c.type("/leave now")
        val refuse = CompletableDeferred<Unit>()
        room.sendAnswer = { runBlocking { refuse.await() }; throw FfiException.Refused(Refusal.COMMAND_NOT_SENT) }
        s.send(c, SendAvailability.Allowed)
        c.addQuote(quote("q3"))
        c.addQuote(quote("q1"))
        refuse.complete(Unit)
        val refused = c.state.await("refused") { !it.sending && it.error != null }
        // The text stays in the field, with the sentence for a command with quotes.
        assertEquals("/leave now", refused.text)
        assertEquals(text("mobile.composer.command_with_quotes"), refused.error)
        assertEquals(listOf("q1", "q3"), refused.quotes.map { it.id })
        // A quote of a message the room no longer shows: its own sentence, the quotes stay.
        c.type("again")
        room.sendAnswer = { throw FfiException.InvalidArgument("quoted") }
        s.send(c, SendAvailability.Allowed)
        val gone = c.state.await("refused") { !it.sending && it.error != null }
        assertEquals(text("mobile.composer.quote_unavailable"), gone.error)
        assertEquals(listOf("q1", "q3"), gone.quotes.map { it.id })
        // Cancelled by the user: the next send quotes nothing.
        c.removeQuote("q1")
        c.removeQuote("q3")
        room.sendAnswer = { "id" }
        c.type("fine")
        s.send(c, SendAvailability.Allowed)
        waitUntil("sent") { "send:fine" in room.calls }
    }

    @Test
    fun aRoomThatTakesNoMessagesSaysWhyWithItsHeader() = runBlocking<Unit> {
        val c = Composer()
        val s = opened(c)
        room.publish(timeline(message("a", 1), send = SendAvailability.ReadOnly))
        s.timeline.await("header") { it?.header?.send == SendAvailability.ReadOnly }
        c.type("hi")
        room.sendAnswer = { throw FfiException.Refused(Refusal.ROOM_NOT_WRITABLE) }
        s.send(c, SendAvailability.Allowed)
        val refused = c.state.await("refused") { !it.sending && it.error != null }
        assertEquals(text("room_composer.block.read_only"), refused.error)
    }

    @Test
    fun eachRefusalKindHasItsOwnSentence() {
        val sentences = Refusal.entries.map { ErrorText.refusal(it, null) }
        assertEquals(sentences.size, sentences.toSet().size)
        sentences.forEach(::assertResolvable)
        assertEquals(text("admin.not_allowed"), ErrorText.refusal(Refusal.NOT_ALLOWED, null))
        assertEquals(text("mobile.refusal.message_locked"), ErrorText.refusal(Refusal.MESSAGE_LOCKED, null))
        assertEquals(text("mobile.refusal.room_not_writable"), ErrorText.refusal(Refusal.ROOM_NOT_WRITABLE, SendAvailability.Allowed))
        assertEquals(text("room_composer.block.muted"), ErrorText.refusal(Refusal.ROOM_NOT_WRITABLE, SendAvailability.Muted))
        assertEquals(text("mobile.refusal.command_not_sent"), ErrorText.refusal(Refusal.COMMAND_NOT_SENT, null))
        assertEquals(text("mobile.refusal.other"), ErrorText.refusal(Refusal.OTHER, null))
        // Thrown and in records alike; a failed row, a failed page and a failed "mark read".
        val e = FfiException.Refused(Refusal.OTHER)
        assertEquals(ErrorInfo(ErrorKind.Refused(Refusal.OTHER), null), ErrorText.info(e))
        assertEquals(text("mobile.refusal.other"), ErrorText.of(e))
        assertEquals(
            listOf(text("room_timeline.not_sent"), text("mobile.refusal.command_not_sent")),
            RowTexts.failed(Delivery.Failed(ErrorInfo(ErrorKind.Refused(Refusal.COMMAND_NOT_SENT), null))),
        )
        assertEquals(TopState.Failed(ErrorInfo(ErrorKind.Refused(Refusal.NOT_ALLOWED), null)), TimelineView.top(failedPage()))
        assertEquals(text("admin.not_allowed"), ErrorText.of(ErrorInfo(ErrorKind.Refused(Refusal.NOT_ALLOWED), null)))
        // A 5xx is a server error with a fixed reason (no text of the server's).
        assertResolvable(ErrorText.of(ErrorInfo(ErrorKind.Server, "the server failed (HTTP 502)")))
    }

    @Test
    fun aMarkReadRefusedSaysItsSentence() = runBlocking<Unit> {
        val refusing = object : RoomHandle by room {
            override suspend fun markRead(includeThreads: Boolean) {
                throw FfiException.Refused(Refusal.NOT_ALLOWED)
            }
        }
        val s = RoomSession(
            OpenRoom("S", "R"),
            CoroutineScope(scope.coroutineContext + SupervisorJob()),
            scope,
            { room.observer = it; refusing },
            { ZoneId.of("UTC") },
            { posted += it },
            {},
        )
        s.start { true }
        s.phase.await("open") { it == RoomPhase.Open }
        s.markRead()
        waitUntil("said") { posted.isNotEmpty() }
        assertEquals(text("admin.not_allowed"), posted.single())
    }

    @Test
    fun aQuoteAboveTheLoadedPagesIsLoadedBeforeTheSend() = runBlocking<Unit> {
        val c = Composer()
        val s = opened(c)
        // Quoted before leaving the room (or a restart): the room now has only its first page.
        room.publish(timeline(message("new", 2), more = true))
        s.timeline.await("first page") { it?.rows?.size == 1 }
        room.older = { room.publish(timeline(message("old", 1), message("new", 2))) }
        c.addQuote(quote("old"))
        c.type("answer")
        s.send(c, SendAvailability.Allowed)
        c.state.await("sent") { !it.sending && it.text.isEmpty() && it.error == null }
        waitUntil("sent") { room.calls.any { it.startsWith("send") } }
        val calls = room.calls.filter { it == "older" || it.startsWith("send") }
        assertEquals(listOf("older", "send:answer|quoting:old"), calls)
        // A quote of a loaded row loads nothing.
        room.calls.clear()
        c.addQuote(quote("new"))
        c.type("again")
        s.send(c, SendAvailability.Allowed)
        waitUntil("sent again") { "send:again|quoting:new" in room.calls }
        assertFalse("older" in room.calls)
    }

    @Test
    fun aQuoteThatCouldNotBeLoadedSaysSoAndOneThatIsGoneSaysThat() = runBlocking<Unit> {
        val c = Composer()
        val s = opened(c)
        // An older page failed: nothing more is loaded, and the sentence says how to go on.
        room.publish(timeline(message("new", 2), more = true, error = ErrorInfo(ErrorKind.Network, null)))
        s.timeline.await("failed page") { it?.historyError != null }
        room.sendAnswer = { throw FfiException.InvalidArgument("quoted") }
        c.addQuote(quote("old"))
        c.type("answer")
        s.send(c, SendAvailability.Allowed)
        val notLoaded = c.state.await("refused") { !it.sending && it.error != null }
        assertEquals(text("mobile.composer.quote_not_loaded"), notLoaded.error)
        assertEquals(listOf("old"), notLoaded.quotes.map { it.id })
        assertFalse("older" in room.calls)
        assertResolvable(text("mobile.composer.quote_not_loaded"))
        // The whole room is loaded and the message is not in it: it is gone.
        room.publish(timeline(message("new", 2), epoch = 2u))
        s.timeline.await("whole room") { it?.hasMoreBefore == false }
        c.type("answer 2")
        s.send(c, SendAvailability.Allowed)
        val gone = c.state.await("refused") { !it.sending && it.error != null && it.text.endsWith("2") }
        assertEquals(text("mobile.composer.quote_unavailable"), gone.error)
    }

    @Test
    fun aSendThatQuotesADeletedMessageAsksForNoPage() = runBlocking<Unit> {
        val c = Composer()
        val s = opened(c)
        room.publish(timeline(message("a", 10), message("b", 20), more = true, from = 10))
        s.timeline.await("first page") { it?.rows?.size == 2 }
        room.older = { room.publish(timeline(message("old", 1), message("a", 10), message("b", 20))) }
        room.sendAnswer = { throw FfiException.InvalidArgument("quoted") }
        c.addQuote(quote("gone", 15))
        c.type("answer")
        s.send(c, SendAvailability.Allowed)
        val gone = c.state.await("refused") { !it.sending && it.error != null }
        assertEquals(text("mobile.composer.quote_unavailable"), gone.error)
        assertEquals(listOf(quote("gone", 15)), gone.quotes)
        assertEquals(listOf("send:answer|quoting:gone"), room.calls.filter { it == "older" || it.startsWith("send") })
    }

    /** An own message a retry found on the server stands above a gap, in a room and in a thread. */
    @Test
    fun aQuoteInTheGapBelowAFoundMessageIsLoaded() = runBlocking<Unit> {
        val info = io.github.sokolcloud.rustket.ffi.ThreadInfo(
            "P", message("P", 1), null, text("room_panel.thread"), 60u, io.github.sokolcloud.rustket.ffi.FollowState.FOLLOWING, null,
        )
        for (thread in listOf(null, info)) {
            val c = Composer()
            val s = opened(c)
            room.calls.clear()
            room.publish(timeline(message("found", 5), message("new", 20), more = true, thread = thread, from = 20))
            s.timeline.await("first page") { it?.rows?.size == 2 }
            room.older = {
                room.publish(timeline(message("found", 5), message("old", 10), message("new", 20), more = true, thread = thread, from = 10))
            }
            c.addQuote(quote("old", 10))
            c.type("answer")
            s.send(c, SendAvailability.Allowed)
            waitUntil("sent") { room.calls.any { it.startsWith("send") } }
            assertEquals(
                listOf("older", "send:answer|quoting:old"),
                room.calls.filter { it == "older" || it.startsWith("send") },
            )
        }
    }

    @Test
    fun aQuoteEarlierThanTheLoadedRowsIsLoadedOnlyUntilItsTime() = runBlocking<Unit> {
        val c = Composer()
        val s = opened(c)
        room.publish(timeline(message("new", 20), more = true, from = 20))
        s.timeline.await("first page") { it?.rows?.size == 1 }
        // The page reaches past the time of both; one of them is not on it.
        room.older = { room.publish(timeline(message("older", 5), message("old", 10), message("new", 20), more = true, from = 5)) }
        c.addQuote(quote("old", 10))
        c.type("answer")
        s.send(c, SendAvailability.Allowed)
        waitUntil("sent") { "send:answer|quoting:old" in room.calls }
        assertEquals(1, room.calls.count { it == "older" })
        c.state.await("sent") { !it.sending }
        room.publish(timeline(message("new", 20), more = true, epoch = 2u, from = 20))
        s.timeline.await("first page again") { it?.rows?.size == 1 }
        room.calls.clear()
        room.sendAnswer = { throw FfiException.InvalidArgument("quoted") }
        c.addQuote(quote("gone", 8))
        c.type("again")
        s.send(c, SendAvailability.Allowed)
        val gone = c.state.await("refused") { !it.sending && it.error != null }
        assertEquals(text("mobile.composer.quote_unavailable"), gone.error)
        assertEquals(1, room.calls.count { it == "older" })
    }

    /** The refusal is judged by the timeline the facade has, not by the one the observer has got so far. */
    @Test
    fun aRefusalIsJudgedByTheNewestTimeline() = runBlocking<Unit> {
        val c = Composer()
        val s = opened(c)
        room.publish(timeline(message("new", 20), more = true, from = 20))
        s.timeline.await("first page") { it?.rows?.size == 1 }
        room.older = { room.published = timeline(message("older", 5), message("new", 20), more = true, from = 5) }
        room.sendAnswer = { throw FfiException.InvalidArgument("quoted") }
        c.addQuote(quote("gone", 10))
        c.type("answer")
        s.send(c, SendAvailability.Allowed)
        val gone = c.state.await("refused") { !it.sending && it.error != null }
        assertEquals(text("mobile.composer.quote_unavailable"), gone.error)
        assertEquals(1, room.calls.count { it == "older" })
    }

    @Test
    fun noRowSaysWhatIsLoaded() {
        val failed = Delivery.Failed(ErrorInfo(ErrorKind.Network, null))
        val own = arrayOf(
            message("sending", 1, delivery = Delivery.Sending),
            message("failed", 2, delivery = failed),
            message("told", 3, ephemeral = true),
            // Found on the server by a retry: above a gap.
            message("found", 4),
        )
        val mixed = timeline(*own, message("a", 10), message("b", 20), more = true, from = 10)
        assertTrue(QuoteRules.needsOlder(mixed, listOf(quote("z", 5))))
        assertFalse(QuoteRules.needsOlder(mixed, listOf(quote("z", 11))))
        // Before the first page no time is known, whatever rows there are: nothing is known to be gone.
        val saved = timeline(message("a", 10), more = true, loaded = false, saved = true)
        assertTrue(QuoteRules.notLoaded(saved, listOf(quote("z", 11))))
    }

    @Test
    fun aTextTooLongWithItsQuotesSaysSo() {
        fun of(max: UInt, quoting: Boolean) = SendText.failure(ErrorInfo(ErrorKind.MessageTooLong(max), null), quoting = quoting)
        assertEquals(text("room_composer.too_long", "count" to 5000L), of(5000u, quoting = false))
        assertEquals(text("mobile.composer.too_long_quotes", "count" to 5000L), of(5000u, quoting = true))
        for (n in listOf(1u, 2u, 5u, 21u)) assertResolvable(of(n, quoting = true))
    }

    @Test
    fun aReplyQuotesAtMostWhatARestartKeeps() {
        val c = Composer()
        for (i in 1..Composer.MAX_QUOTES) assertTrue(c.addQuote(quote("q$i")))
        assertFalse("one more is refused", c.addQuote(quote("extra")))
        assertEquals(Composer.MAX_QUOTES, c.state.value.quotes.size)
        // A message quoted already is no new quote.
        assertTrue(c.addQuote(quote("q1")))
        // Everything chosen survives a restart.
        assertEquals(c.state.value.quotes, DraftRules.quotesForSavedState(c.state.value.quotes))
        assertResolvable(SendText.quoteLimit())
        // A plural group: right in Russian for any limit.
        assertEquals(text("mobile.composer.quote_limit", "count" to 20), SendText.quoteLimit())
        for (n in listOf(1, 2, 5, 21)) assertResolvable(text("mobile.composer.quote_limit", "count" to n))
    }

    @Test
    fun aThreadsParentCountsAsLoadedForAQuote() {
        val parent = message("P", 1)
        val info = io.github.sokolcloud.rustket.ffi.ThreadInfo(
            "P", parent, null, text("room_panel.thread"), 60u, io.github.sokolcloud.rustket.ffi.FollowState.FOLLOWING, null,
        )
        val thread = timeline(message("r60", 60), more = true, thread = info, from = 60)
        // The parent is never a row: quoting it needs no older page, nor is a refusal blamed on it.
        assertFalse(QuoteRules.needsOlder(thread, listOf(quote("P"))))
        assertFalse(QuoteRules.notLoaded(thread, listOf(quote("P"))))
        // A reply above the loaded page still does.
        assertTrue(QuoteRules.needsOlder(thread, listOf(quote("P"), quote("r1"))))
        // By its time as in a room: one above what is loaded, and one deleted below that.
        assertTrue(QuoteRules.needsOlder(thread, listOf(quote("P", 1), quote("r1", 2))))
        assertFalse(QuoteRules.needsOlder(thread, listOf(quote("P", 1), quote("r61", 61))))
        assertFalse(QuoteRules.notLoaded(thread, listOf(quote("P", 1), quote("r61", 61))))
        // A parent that failed to load is never brought by a page either (V2).
        val failed = timeline(
            message("r60", 60),
            more = true,
            thread = info.copy(parent = null, parentError = io.github.sokolcloud.rustket.ffi.ErrorInfo(io.github.sokolcloud.rustket.ffi.ErrorKind.Network, null)),
        )
        assertFalse(QuoteRules.needsOlder(failed, listOf(quote("P"))))
        // Still loading (no error): it may yet come with the thread, not with a page; asked as before.
        assertTrue(QuoteRules.needsOlder(timeline(message("r60", 60), more = true, thread = info.copy(parent = null)), listOf(quote("P"))))
    }

    @Test
    fun aThreadsOldestMessageLoadedIsAReplyNotItsParent() {
        val info = io.github.sokolcloud.rustket.ffi.ThreadInfo(
            "P", message("P", 1), null, text("room_panel.thread"), 60u, io.github.sokolcloud.rustket.ffi.FollowState.FOLLOWING, null,
        )
        fun view(snapshot: io.github.sokolcloud.rustket.ffi.TimelineSnapshot) = TimelineView.of(snapshot, java.time.ZoneOffset.UTC)
        val v = view(timeline(message("r59", 59), message("r60", 60), more = true, thread = info))
        // The parent is the list's last message, above the place where older replies come.
        assertEquals("P", v.oldest)
        assertEquals(TimelineItem.messageKey("r59"), v.oldestLoaded)
        assertTrue(v.indexOfKey(v.oldestLoaded!!)!! < v.indexOfKey(TimelineItem.Top(TopState.More).key)!!)
        // A room's is its last; no reply loaded: none.
        assertEquals(TimelineItem.messageKey("m1"), view(timeline(message("m1", 1), message("m2", 2), more = true)).oldestLoaded)
        assertNull(view(timeline(more = true, thread = info)).oldestLoaded)
    }

    @Test
    fun manyQuoteBarsScrollInABoundedPlace() {
        assertEquals(3 * QuoteBars.BAR_DP, QuoteBars.maxHeightDp(800))
        assertEquals(QuoteBars.BAR_DP, QuoteBars.maxHeightDp(400))
    }

    @Test
    fun theLongPressSaysWhatItsMenuHolds() {
        // A message the facade may list actions for: "More"; one it lists none for: its one entry.
        assertEquals("room_timeline.more", ReplyRules.menuLabel(mayAct = true))
        assertEquals("room_timeline.act_copy_text", ReplyRules.menuLabel(mayAct = false))
        for (q in listOf(true, false)) assertResolvable(text(ReplyRules.menuLabel(q)))
    }

    @Test
    fun aServerErrorInTheRoomIsThePlainSentence() = runBlocking<Unit> {
        val fixed = ErrorInfo(ErrorKind.Server, "the server failed (HTTP 502)")
        val plain = text("mobile.error.server_generic")
        assertEquals(plain, ErrorText.room(fixed))
        // The row stays when the server is back: it says how it was.
        val was = text("errors.send_unavailable", "status" to "502")
        assertResolvable(was)
        assertEquals(was, SendText.failure(fixed))
        assertEquals(listOf(text("room_timeline.not_sent"), was), RowTexts.failed(Delivery.Failed(fixed)))
        val other = ErrorInfo(ErrorKind.Server, "the server refused")
        assertEquals(plain, SendText.failure(other))
        // Other kinds keep their own sentences.
        assertEquals(text("errors.network"), ErrorText.room(ErrorInfo(ErrorKind.Network, null)))
        // The account has no connection: not the sentence about the sign-in options.
        val offline = text("mobile.invite.not_connected")
        val gone = ErrorInfo(ErrorKind.NotConnected, null)
        assertEquals(offline, ErrorText.room(gone))
        assertEquals(offline, SendText.failure(gone))
        assertEquals(listOf(text("room_timeline.not_sent"), offline), RowTexts.failed(Delivery.Failed(gone)))
        assertEquals(text("mobile.error.not_connected"), ErrorText.of(gone))
        val failing = object : RoomHandle by room {
            override suspend fun markRead(includeThreads: Boolean) {
                throw FfiException.Server("the server failed (HTTP 502)")
            }
        }
        val s = RoomSession(
            OpenRoom("S", "R"),
            CoroutineScope(scope.coroutineContext + SupervisorJob()),
            scope,
            { room.observer = it; failing },
            { ZoneId.of("UTC") },
            { posted += it },
            {},
        )
        s.start { true }
        s.phase.await("open") { it == RoomPhase.Open }
        s.markRead()
        waitUntil("said") { posted.isNotEmpty() }
        assertEquals(plain, posted.single())
    }

    private fun failedPage(): TimelineSnapshot =
        timeline(more = true, error = ErrorInfo(ErrorKind.Refused(Refusal.NOT_ALLOWED), null))
}
