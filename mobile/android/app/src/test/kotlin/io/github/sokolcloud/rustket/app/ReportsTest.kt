package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.waitUntil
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

/**
 * The report sheet (docs/mobile.md, "Reports and blocks"): what it takes, when "Report" is
 * enabled, one send per tap, each end and what it says, what is kept and what goes, and that the
 * description is never written out.
 */
class ReportsTest {
    private val appScope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val sent = CopyOnWriteArrayList<String>()
    private val posted = CopyOnWriteArrayList<LocalizedText>()
    private val logged = CopyOnWriteArrayList<String>()
    @Volatile private var gate: CompletableDeferred<Unit>? = null
    @Volatile private var answer: (ReportTarget) -> Unit = {}

    @After
    fun stop() = appScope.cancel()

    private val room = OpenRoom("srv", "R")
    private val message = ReportTarget.Message(room, null, "m1")
    private val user = ReportTarget.User("u-bob", "Bob Secretname")

    private fun model(max: Int = 2000) = ReportModel(
        { target, description ->
            sent += "$target|$description"
            gate?.await()
            answer(target)
        },
        appScope,
        { max },
        { posted += it },
        { logged += it },
    )

    private suspend fun ReportModel.ended() = state.await("ended") { !it.busy }

    // The rules

    @Test
    fun theTextIsCountedAndTrimmedAsTheFacadeDoes() {
        assertEquals("spam", ReportRules.trimmed("  spam\n"))
        // Rust's white space, not only ASCII: a no-break space, an ideographic space, a line separator, NEL.
        assertEquals("a b", ReportRules.trimmed("\u00A0\u3000a b\u2028\u0085"))
        // Not white space for Rust: kept (the facade would send them).
        assertEquals("\u200Bx\u001C", ReportRules.trimmed("\u200Bx\u001C"))
        assertEquals("", ReportRules.trimmed(" \n\t\u3000"))
        // An emoji of two UTF-16 units is one character.
        assertEquals(1, ReportRules.count("😀"))
        assertEquals(3, ReportRules.count("a😀b"))
        assertFalse(ReportRules.sendable("", 10))
        assertFalse(ReportRules.sendable(" \n ", 10))
        assertTrue(ReportRules.sendable(" spam ", 10))
        assertTrue(ReportRules.sendable("😀".repeat(10), 10))
        assertFalse(ReportRules.sendable("😀".repeat(11), 10))
        // White space around a full text does not count.
        assertTrue(ReportRules.sendable("  " + "é".repeat(10) + "  ", 10))
    }

    @Test
    fun theFieldTakesNoMoreThanTheBoundAndSaysWhatIsLeftWhenLittleIs() {
        val max = 2000
        assertNull(ReportRules.left("", max))
        assertNull(ReportRules.left("x".repeat(max - ReportRules.LEFT_FROM - 1), max))
        assertEquals(ReportRules.LEFT_FROM, ReportRules.left("x".repeat(max - ReportRules.LEFT_FROM), max))
        assertEquals(0, ReportRules.left("x".repeat(max), max))
        // Characters, not UTF-16 units: 1990 emoji leave 10.
        assertEquals(10, ReportRules.left("😀".repeat(1990), max))
        // A paste is cut to what fits, where it was put in, never inside a surrogate pair.
        assertEquals("ab12cd", ReportRules.fit("abcd", "ab123456cd", 6))
        assertEquals("ab😀cd", ReportRules.fit("abcd", "ab😀😀cd", 5))
        assertEquals("abcd", ReportRules.fit("abcd", "ab😀cd", 4))
        assertEquals("😀😀", ReportRules.fit("", "😀😀😀", 2))
        // Within the bound: as typed.
        assertEquals("ab😀cd", ReportRules.fit("abcd", "ab😀cd", 5))
        // The cursor after a cut paste: right after what was kept of it, not at the end of the text.
        assertEquals("ab12cd" to 4, ReportRules.fitted("abcd", "ab123456cd", 6))
        assertEquals("ab😀cd" to 4, ReportRules.fitted("abcd", "ab😀😀cd", 5))
        assertEquals("abcd" to 2, ReportRules.fitted("abcd", "ab😀cd", 4))
        // Not cut: the field keeps its own selection.
        assertEquals("ab😀cd" to null, ReportRules.fitted("abcd", "ab😀cd", 5))
        // What the field holds, the facade takes.
        val pasted = ReportRules.fit("", "😀".repeat(5000), max)
        assertEquals(max, ReportRules.count(pasted))
        assertTrue(ReportRules.sendable(pasted, max))
        assertResolvable(text("mobile.report.left", "n" to 3))
    }

    @Test
    fun eachKindSaysTheDesktopsWords() {
        val author = ReportTarget.Author(room, null, "m1", "Bob")
        assertEquals(text("room_timeline.report_title"), ReportRules.title(message))
        assertEquals(text("moderation.report_user_title", "user" to "Bob"), ReportRules.title(author))
        assertEquals(text("moderation.report_user_title", "user" to "Bob Secretname"), ReportRules.title(user))
        assertEquals(text("room_timeline.report_body"), ReportRules.body(message))
        assertEquals(text("moderation.report_user_body"), ReportRules.body(author))
        assertEquals(text("moderation.report_user_body"), ReportRules.body(user))
        assertEquals(text("room_timeline.reported"), ReportRules.done(message))
        assertEquals(text("moderation.user_reported"), ReportRules.done(author))
        assertEquals(text("moderation.user_reported"), ReportRules.done(user))
        for (t in listOf(message, author, user)) {
            for (x in listOf(ReportRules.title(t), ReportRules.body(t), ReportRules.done(t), ReportRules.failed(t))) assertResolvable(x)
        }
        assertResolvable(text("room_timeline.report_placeholder"))
        assertResolvable(text("room_timeline.report_send"))
        assertResolvable(text("room_timeline.cancel"))
        assertResolvable(text("mobile.report.sending"))
    }

    @Test
    fun eachEndSaysWhetherTheReportWasSentNotSentOrMayHaveBeen() {
        fun kept(e: Throwable, t: ReportTarget = message, sendable: Boolean = true) =
            (ReportRules.end(t, e, sendable) as ReportEnd.Kept).said
        fun failed(why: LocalizedText, t: ReportTarget = message) =
            ReportSaid(text("mobile.report.failed_why", "failed" to ReportRules.failed(t), "why" to why))
        assertEquals(ReportEnd.Sent(text("room_timeline.reported")), ReportRules.end(message, null, true))
        assertEquals(ReportEnd.Sent(text("moderation.user_reported")), ReportRules.end(user, null, true))
        // Not sent: the reason, after the desktop's "Couldn't …".
        assertEquals(failed(text("admin.not_allowed")), kept(FfiException.Refused(Refusal.NOT_ALLOWED)))
        assertEquals(failed(text("mobile.refusal.message_gone")), kept(FfiException.Refused(Refusal.MESSAGE_GONE)))
        assertEquals(failed(text("mobile.refusal.unknown_user"), user), kept(FfiException.Refused(Refusal.UNKNOWN_USER), user))
        assertEquals(failed(text("mobile.error.not_signed_in")), kept(FfiException.NotSignedIn()))
        assertEquals(failed(text("mobile.add_server.https_only")), kept(FfiException.CleartextNotAllowed("x")))
        assertEquals(failed(text("mobile.room.closed_gone")), kept(FfiException.UnknownRoom()))
        assertEquals(ReportSaid(text("mobile.report.not_connected")), kept(FfiException.NotConnected()))
        // A report of the same target still under way; a text the facade does not take.
        assertEquals(ReportSaid(text("mobile.report.in_flight")), kept(FfiException.InvalidArgument("busy")))
        assertEquals(ReportSaid(text("mobile.report.write_first")), kept(FfiException.InvalidArgument("empty"), sendable = false))
        assertEquals(failed(text("errors.rate_limited")), kept(FfiException.RateLimited(null)))
        assertEquals(failed(text("errors.certificate", "host" to "h")), kept(FfiException.Certificate("h")))
        // It may have been filed: the facade's word.
        for (e in listOf(
            FfiException.Network("x"), FfiException.Timeout(), FfiException.Server("x"), FfiException.Internal("x"), FfiException.Tls("x"),
            FfiException.Cancelled(), FfiException.AccountStopped(), IllegalStateException(),
        )) {
            assertEquals("$e", ReportSaid(text("mobile.report.maybe_sent"), unsure = true), kept(e))
        }
        for (e in listOf(FfiException.Refused(Refusal.NOT_ALLOWED), FfiException.NotConnected(), FfiException.InvalidArgument("x"), FfiException.Network("x"))) {
            assertResolvable(kept(e).text)
            assertResolvable(kept(e, user).text)
        }
        assertResolvable(text("mobile.report.write_first"))
    }

    // The sheet

    /** A drag or a tap outside loses no text; "Cancel" and Back close the sheet over it. */
    @Test
    fun aGestureClosesOnlyASheetWithoutText() {
        fun state(text: String, busy: Boolean = false) = ReportState(target = message, text = text, busy = busy)
        assertTrue(ReportRules.closesByGesture(state("")))
        assertTrue("blank", ReportRules.closesByGesture(state(" \n\u3000")))
        assertFalse(ReportRules.closesByGesture(state("s")))
        assertFalse(ReportRules.closesByGesture(state("spam", busy = true)))
        assertFalse(ReportRules.closesByGesture(state("", busy = true)))
        val m = model()
        m.open(message, null)
        m.type("spam")
        m.dismiss()
        assertFalse(m.state.value.open)
        val sheet = source("ui/ReportSheet.kt")
        assertTrue(sheet.contains("confirmValueChange = { it != SheetValue.Hidden || ReportRules.closesByGesture(model.state.value) },"))
        assertTrue(sheet.contains("BackHandler(enabled = !state.busy && !ReportRules.closesByGesture(state), onBack = model::dismiss)"))
        assertTrue(sheet.contains("TextButton(onClick = model::dismiss, enabled = !state.busy"))
        assertTrue(sheet.contains("val gesture = { if (ReportRules.closesByGesture(model.state.value)) model.dismiss() }"))
        assertTrue(sheet.contains("AppSheet(onDismissRequest = gesture,"))
        assertTrue(sheet.contains("val stays by rememberUpdatedState(!ReportRules.closesByGesture(state))"))
        assertTrue(sheet.contains("LaunchedEffect(sheet) { sheet.keepShown { stays } }"))
    }

    @Test
    fun reportIsEnabledForATextTheFacadeTakesAndSendsItOnce() = runBlocking<Unit> {
        val m = model(max = 10)
        assertFalse(m.canSend())
        m.open(message, null)
        assertFalse("empty", m.canSend())
        assertTrue(m.type("   "))
        assertFalse("blank", m.canSend())
        assertTrue(m.type("  spam  "))
        assertTrue(m.canSend())
        // Over the bound: the field keeps what fits.
        assertTrue(m.type("  spam  and more and more"))
        assertEquals(10, ReportRules.count(m.state.value.text))
        gate = CompletableDeferred()
        m.send()
        val busy = m.state.value
        assertTrue(busy.busy)
        assertFalse("busy: no second tap", m.canSend(busy))
        // While it runs: no second send, no typing, no dismissal, no other report.
        m.send()
        assertFalse(m.type("other"))
        m.dismiss()
        m.open(user, null)
        assertEquals(message, m.state.value.target)
        waitUntil("sent") { sent.size == 1 }
        gate!!.complete(Unit)
        m.state.await("closed") { !it.open }
        // The text as typed: the facade trims it.
        assertEquals(listOf("Message|  spam  an"), sent.toList())
        waitUntil("said") { posted.isNotEmpty() }
        assertEquals(listOf(text("room_timeline.reported")), posted.toList())
        assertEquals("", m.state.value.text)
    }

    @Test
    fun aRefusalOrNoConnectionKeepsTheSheetAndTheTextAndSaysWhy() = runBlocking<Unit> {
        val m = model()
        m.open(user, null)
        m.type("they spam")
        answer = { throw FfiException.Refused(Refusal.UNKNOWN_USER) }
        m.send()
        val refused = m.ended()
        assertTrue(refused.open)
        assertEquals("they spam", refused.text)
        assertEquals(
            ReportSaid(text("mobile.report.failed_why", "failed" to text("moderation.report_user_failed"), "why" to text("mobile.refusal.unknown_user"))),
            refused.said,
        )
        answer = { throw FfiException.NotConnected() }
        m.send()
        val offline = m.state.await("not connected") { !it.busy && it.said?.text?.key == "mobile.report.not_connected" }
        assertEquals("they spam", offline.text)
        assertTrue(m.canSend(offline))
        // Nothing posted: the sheet says it.
        assertTrue(posted.isEmpty())
        assertEquals(2, sent.size)
    }

    @Test
    fun anUnknownOutcomeKeepsTheSheetSaysItMayHaveBeenSentAndSendsNothingByItself() = runBlocking<Unit> {
        val m = model()
        m.open(message, null)
        m.type("spam")
        answer = { throw FfiException.Timeout() }
        m.send()
        val s = m.ended()
        assertTrue(s.open)
        assertEquals("spam", s.text)
        assertEquals(ReportSaid(text("mobile.report.maybe_sent"), unsure = true), s.said)
        // The person decides: "Report" is enabled again, and nothing was sent a second time.
        assertTrue(m.canSend(s))
        Thread.sleep(50)
        assertEquals(1, sent.size)
        // A new send clears the line while it runs.
        answer = {}
        gate = CompletableDeferred()
        m.send()
        assertNull(m.state.value.said)
        gate!!.complete(Unit)
        m.state.await("closed") { !it.open }
    }

    @Test
    fun aSheetClosedWhileItsReportRunsLetsItEndAndSaysHowByANotice() = runBlocking<Unit> {
        val m = model()
        val over = NavState()
        m.open(message, over)
        m.type("spam")
        gate = CompletableDeferred()
        answer = { throw FfiException.Refused(Refusal.MESSAGE_GONE) }
        m.send()
        waitUntil("sent") { sent.size == 1 }
        // The navigation changed: the sheet closes, its text goes, the report goes on.
        m.closeUnless { it == NavState(selected = "other") }
        assertFalse(m.state.value.open)
        assertEquals("", m.state.value.text)
        // Another report may be opened meanwhile; the old answer does not touch it.
        m.open(user, null)
        gate!!.complete(Unit)
        waitUntil("said") { posted.isNotEmpty() }
        assertEquals(
            listOf(text("mobile.report.failed_why", "failed" to text("room_timeline.report_failed"), "why" to text("mobile.refusal.message_gone"))),
            posted.toList(),
        )
        assertEquals(user, m.state.value.target)
        assertNull(m.state.value.said)
        assertFalse(m.state.value.busy)
    }

    @Test
    fun aClosedSheetsNoticeNeverSaysTheTextIsKeptAndSaysTheFacadesWord() = runBlocking<Unit> {
        val m = model()
        val cases = listOf(
            // The text went with the sheet: only that nothing was sent.
            FfiException.NotConnected() to text("mobile.report.not_sent_offline"),
            // A report running at a sign-out gets its own answer; this one never began.
            FfiException.NotSignedIn() to
                text("mobile.report.failed_why", "failed" to text("room_timeline.report_failed"), "why" to text("mobile.error.not_signed_in")),
            FfiException.AccountStopped() to text("mobile.report.maybe_sent"),
        )
        for ((error, said) in cases) {
            posted.clear()
            sent.clear()
            m.open(message, null)
            m.type("spam")
            gate = CompletableDeferred()
            answer = { throw error }
            m.send()
            waitUntil("sent") { sent.size == 1 }
            m.close()
            gate!!.complete(Unit)
            waitUntil("said") { posted.isNotEmpty() }
            assertEquals(listOf(said), posted.toList())
            m.state.await("ended") { !it.busy }
        }
        // While the sheet is open, the line says the text is kept (it is).
        posted.clear()
        gate = null
        answer = { throw FfiException.NotConnected() }
        m.open(message, null)
        m.type("spam")
        m.send()
        val open = m.state.await("said") { it.said != null }
        assertEquals(text("mobile.report.not_connected"), open.said!!.text)
        assertEquals("spam", open.text)
        assertTrue(posted.isEmpty())
        assertResolvable(text("mobile.report.not_sent_offline"))
        assertResolvable(text("mobile.report.maybe_sent"))
    }

    @Test
    fun theSheetStaysWhileItsNavigationDoesAndItsTextGoesWithIt() {
        val m = model()
        val over = NavState(selected = "srv")
        m.open(user, over)
        m.type("text")
        m.closeUnless { it == over }
        assertTrue(m.state.value.open)
        assertEquals("text", m.state.value.text)
        m.dismiss()
        assertFalse(m.state.value.open)
        assertEquals("", m.state.value.text)
        // Opened again: empty.
        m.open(user, over)
        assertEquals("", m.state.value.text)
        assertFalse(m.canSend())
    }

    @Test
    fun theDescriptionAndTheNamesAreNeverWrittenOut() = runBlocking<Unit> {
        val m = model()
        m.open(ReportTarget.Author(room, null, "m1", "Bob Secretname"), NavState())
        m.type("secret-description")
        answer = { throw FfiException.Network("n") }
        m.send()
        m.ended()
        for (out in listOf(m.toString(), m.state.value.toString(), m.state.value.target.toString(), logged.joinToString())) {
            assertFalse(out, out.contains("secret-description"))
            assertFalse(out, out.contains("Secretname"))
        }
        assertFalse(user.toString().contains("Bob"))
        assertFalse(message.toString().contains("m1"))
        // The notices and sentences carry no text of the user's.
        assertFalse(posted.any { "secret" in it.toString() })
        assertFalse(m.state.value.said.toString().contains("secret"))
    }

    // Wiring the unit tests cannot see

    private fun source(path: String): String {
        val rel = "src/main/kotlin/io/github/sokolcloud/rustket/$path"
        val file = listOf(java.io.File(rel), java.io.File("app/$rel")).firstOrNull { it.isFile } ?: error("$rel not found")
        return SourceGuard.stripComments(file.readText())
    }

    private fun mainRoot(): java.io.File {
        val rel = "src/main/kotlin/io/github/sokolcloud/rustket"
        return listOf(java.io.File(rel), java.io.File("app/$rel")).first { it.isDirectory }
    }

    /** The sheet opens only from the menu's two entries and the card's row. */
    @Test
    fun theSheetIsOpenedOnlyFromTheMenusTwoEntriesAndTheCardsRow() {
        val opens = HashMap<String, Int>()
        val fromCard = HashMap<String, Int>()
        mainRoot().walk().filter { it.isFile && it.extension == "kt" }.forEach { f ->
            val code = SourceGuard.stripComments(f.readText())
            Regex("""\bopenReport\(""").findAll(code).count().takeIf { it > 0 }?.let { opens[f.name] = it }
            Regex("""\breportFromCard\(""").findAll(code).count().takeIf { it > 0 }?.let { fromCard[f.name] = it }
            // The model's own opening: only through AppCore.openReport.
            if (f.name != "AppCore.kt") assertFalse(f.name, Regex("""report\??\.open\(""").containsMatchIn(code))
        }
        // AppCore: its definition and the card's call; the menu: one call for both entries.
        assertEquals(mapOf("AppCore.kt" to 2, "MessageActions.kt" to 1), opens.toMap())
        assertEquals(mapOf("AppCore.kt" to 1, "Admin.kt" to 1), fromCard.toMap())
        val menu = source("ui/MessageActions.kt")
        assertTrue(menu.contains("MenuItem.REPORT, MenuItem.REPORT_USER ->\n                            ReportRules.ofMenu(item, session.key, session.thread, open.row)?.let { core.openReport(session.key.serverId, it) }"))
        val card = source("ui/Admin.kt")
        assertTrue(card.contains(".clickable(enabled = model.takesATap(state), role = Role.Button) { core.reportFromCard(model) }"))
        assertTrue(card.contains("if (report) {"))
        val core = source("app/AppCore.kt")
        assertTrue(core.contains("entry(serverId)?.report?.open(target, navFlow.value)"))
        assertTrue(core.contains("for (e in accountsFlow.value) e.report.closeUnless { over -> over == nav || navFlow.value == over }"))
        assertTrue(core.contains("entry.report.close()"))
    }

    /** The description reaches no log call, no saved state and no disk. */
    @Test
    fun theDescriptionReachesNoLogNoSavedStateAndNoDisk() {
        val model = source("app/Moderation.kt")
        val sheet = source("ui/ReportSheet.kt")
        for ((name, code) in listOf("Moderation.kt" to model, "ReportSheet.kt" to sheet)) {
            for (banned in listOf("Log.", "print(", "println(", "SharedPreferences", "DataStore", "writeText", "FileOutputStream", "rememberSaveable", "Saver", "SavedStateHandle")) {
                assertFalse("$banned in $name", code.contains(banned))
            }
            // Each log line names kinds only.
            for (line in code.lines().filter { Regex("""\blog\(""").containsMatchIn(it) }) {
                for (word in listOf("description", "text", "said", "name", "state")) assertFalse("$word logged in $name: $line", line.contains(word))
            }
        }
        // The rest of its path (the account's calls in AppCore, the room handle) writes none of it out.
        for (path in listOf("app/AppCore.kt", "app/RoomSession.kt")) {
            val lines = source(path).lines().filter { it.contains("description") }
            assertTrue("description in $path", lines.isNotEmpty())
            for (line in lines) {
                for (banned in listOf("log(", "Log.", "print")) assertFalse("$banned with the description in $path: $line", line.contains(banned))
            }
        }
        // The whole of the account's report calls and the room handle's two calls: nothing written out at all.
        val core = source("app/AppCore.kt")
        val calls = core.substring(core.indexOf("private fun reportCalls("), core.indexOf("private fun reportHandle("))
        val handle = source("app/RoomSession.kt").let { r -> r.substring(r.indexOf("class FfiRoomHandle")) }
            .substringBefore("\nclass RoomSession(").lines().filter { it.contains("fun report") && it.contains("description") }
        assertEquals(2, handle.size)
        for (code in listOf(calls) + handle) {
            for (banned in listOf("log(", "Log.", "print", "post(")) assertFalse("$banned in the report's path: $code", code.contains(banned))
        }
        assertEquals(1, Regex("""\blog\(""").findAll(model).count())
        assertTrue(model.contains("""log("report ${'$'}target failed: ${'$'}{error.javaClass.simpleName}")"""))
        // No report composable saves state, by itself or through a call.
        val (saving, target) = SourceGuard.savingFunctions(mainRoot())
        val sheetFile = mainRoot().resolve("ui/ReportSheet.kt")
        for (fn in listOf("ReportSheetHost", "ReportField", "ReportSaidLine")) assertFalse("$fn saves state", target(sheetFile, fn) in saving)
        // The activity's saved state holds nothing of it.
        val activity = source("MainActivity.kt")
        assertFalse(activity.contains("report", ignoreCase = true))
    }
}
