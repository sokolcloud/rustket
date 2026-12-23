package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.AccountDeletion
import io.github.sokolcloud.rustket.ffi.AuthRejection
import io.github.sokolcloud.rustket.ffi.DeletionConfirm
import io.github.sokolcloud.rustket.ffi.DeletionOutcome
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.FileToSend
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.OwnProfile
import io.github.sokolcloud.rustket.ffi.ProfileCheck
import io.github.sokolcloud.rustket.ffi.ProfileEdits
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.SignedOutReason
import io.github.sokolcloud.rustket.waitUntil
import java.io.File
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * The own account's deletion: its pure rules, its model over a fake facade and the real profile
 * screen's model, and guards over the sheet's source, which no JVM test draws.
 */
class DeleteAccountTest {
    private class Sent(val secret: String, val relinquish: Boolean) {
        // Never the secret, also in a test's failure message.
        override fun toString(): String = "Sent(relinquish=$relinquish)"
    }

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val appScope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val posted = CopyOnWriteArrayList<LocalizedText>()
    private val logs = CopyOnWriteArrayList<String>()
    private val sent = CopyOnWriteArrayList<Sent>()
    private val reads = AtomicInteger()
    private val deleted = AtomicInteger()
    private val ends = CopyOnWriteArrayList<DeleteEnd>()

    /** The login screen says the end itself. */
    @Volatile private var told = false
    @Volatile private var current: OwnProfile = ownProfile()
    @Volatile private var gate: CompletableDeferred<Unit>? = null
    @Volatile private var answer: () -> DeletionOutcome = { DeletionOutcome.Deleted }

    @After
    fun stop() {
        scope.cancel()
        appScope.cancel()
    }

    private val calls = DeleteCalls { secret, relinquish ->
        sent += Sent(secret, relinquish)
        gate?.await()
        answer()
    }

    private val profileCalls = object : ProfileCalls {
        override suspend fun profile(): OwnProfile = current.also { reads.incrementAndGet() }

        override fun check(edits: ProfileEdits) = ProfileCheck(null, null, null, false)

        override suspend fun save(edits: ProfileEdits): OwnProfile = current

        override suspend fun setAvatar(file: FileToSend) = Unit

        override suspend fun resetAvatar() = Unit
    }

    private suspend fun models(): Pair<ProfileModel, DeleteModel> {
        val p = ProfileModel(
            profileCalls,
            scope,
            appScope,
            stage = { _, _ -> throw IllegalStateException() },
            dropCopy = {},
            post = { posted += it },
            log = { logs += it },
        )
        p.open()
        p.state.await("profile read") { it.open && it.profile != null && !it.loading }
        return p to DeleteModel(
            calls,
            p,
            appScope,
            post = { posted += it },
            log = { logs += it },
            deleted = { deleted.incrementAndGet() },
            ended = {
                ends += it
                told
            },
        )
    }

    /** The profile says that [confirm] confirms, and the sheet opens for it. */
    private suspend fun openFor(p: ProfileModel, m: DeleteModel, confirm: DeletionConfirm) {
        current = ownProfile(deletion = AccountDeletion(true, confirm))
        p.stateChanged()
        p.state.await("$confirm confirms") { it.profile?.deletion?.confirm == confirm }
        m.open(confirm)
        assertTrue(m.state.value.open)
    }

    private suspend fun ended(m: DeleteModel) {
        m.running.await("the call ended") { !it }
    }

    private fun same(what: String, expected: Any?, actual: Any?) = assertTrue("$what differs", expected == actual)

    /** [condition] holds for the whole of a short window (something must not happen). */
    private fun holds(what: String, condition: () -> Boolean) {
        val until = System.nanoTime() + 300_000_000
        while (System.nanoTime() < until) {
            assertTrue(what, condition())
            Thread.sleep(10)
        }
    }

    private val rooms = DeletionOutcome.LastOwner(listOf("general", "ops"), 2u, listOf("diary"), 3u)
    private val asked = OwnerRooms(listOf("general", "ops"), 2, listOf("diary"), 3)

    private fun open(confirm: DeletionConfirm = DeletionConfirm.PASSWORD, secret: String = "") =
        DeletionState(open = true, visit = 1, confirm = confirm, secret = secret)

    // The rules.

    @Test
    fun theButtonTakesATapOnlyWithATextAndNoCall() {
        val s = open(secret = MARK)
        assertTrue(DeleteRules.canSubmit(s, takes = true))
        assertFalse(DeleteRules.canSubmit(s, takes = false))
        assertFalse(DeleteRules.canSubmit(s.copy(sending = true), takes = true))
        assertFalse(DeleteRules.canSubmit(s.copy(open = false), takes = true))
        for (blank in listOf("", "  ")) assertFalse(DeleteRules.canSubmit(s.copy(secret = blank), takes = true))
        assertTrue(DeleteRules.canSubmit(s.copy(owner = OwnerRooms()), takes = true))
    }

    @Test
    fun theFieldFollowsWhatConfirms() {
        assertEquals("legal.delete_password", DeleteRules.fieldLabel(DeletionConfirm.PASSWORD).key)
        assertEquals("legal.delete_username", DeleteRules.fieldLabel(DeletionConfirm.USERNAME).key)
        assertTrue(DeleteRules.secure(DeletionConfirm.PASSWORD))
        assertFalse(DeleteRules.secure(DeletionConfirm.USERNAME))
        assertEquals(CredentialRules.MAX_PASSWORD, DeleteRules.fit("", "a".repeat(2_000)).length)
    }

    @Test
    fun eachErrorHasItsSentence() {
        val password = DeletionConfirm.PASSWORD
        val unknown = DeleteEnd.Failed(text("mobile.delete.unknown"), clear = true, unsure = true)
        val lost = listOf(
            FfiException.Network("x"), FfiException.Timeout(), FfiException.Server("SERVER-TEXT"), FfiException.Internal("x"),
            // Also an error after the request was written.
            FfiException.Tls("x"), IllegalStateException("x"),
        ) + AuthRejection.entries.map { FfiException.Unauthorized(it) }
        for (e in lost) for (c in DeletionConfirm.entries) assertEquals(e.javaClass.simpleName, unknown, DeleteRules.end(c, e))
        assertEquals(DeleteEnd.Stopped, DeleteRules.end(password, FfiException.AccountStopped()))

        val wrong = DeleteRules.end(password, FfiException.TwoFactorInvalid()) as DeleteEnd.Failed
        assertEquals("legal.delete_wrong_password", wrong.text.key)
        assertTrue(wrong.atField && wrong.clear && wrong.reread)
        val wrongName = DeleteRules.end(DeletionConfirm.USERNAME, FfiException.TwoFactorInvalid()) as DeleteEnd.Failed
        assertEquals("legal.delete_wrong_username", wrongName.text.key)
        assertTrue(wrongName.atField && !wrongName.clear)

        val off = DeleteRules.end(password, FfiException.Refused(Refusal.NOT_ALLOWED)) as DeleteEnd.Failed
        assertEquals("legal.delete_not_allowed", off.text.key)
        assertEquals("legal.delete_not_allowed", off.notice.key)
        assertTrue(off.reread && off.clear && !off.atField)
        val other = DeleteRules.end(password, FfiException.Refused(Refusal.OTHER)) as DeleteEnd.Failed
        assertEquals("mobile.refusal.other", other.text.key)
        assertFalse(other.clear || other.reread)
        val offline = DeleteRules.end(password, FfiException.NotConnected()) as DeleteEnd.Failed
        assertEquals("mobile.admin.not_connected", offline.text.key)
        assertEquals(text("legal.delete_failed", "error" to text("mobile.admin.not_connected")), offline.notice)
        val long = DeleteRules.end(password, FfiException.InvalidArgument("x")) as DeleteEnd.Failed
        assertEquals("mobile.profile.password_too_long", long.text.key)
        assertTrue(long.atField)
        assertEquals("legal.delete_wrong_username", (DeleteRules.end(DeletionConfirm.USERNAME, FfiException.InvalidArgument("x")) as DeleteEnd.Failed).text.key)

        val rate = DeleteRules.end(password, FfiException.RateLimited(3_000u)) as DeleteEnd.Failed
        assertEquals(text("legal.delete_failed", "error" to ErrorText.rateLimited(3_000u)), rate.text)
        for (e in listOf(FfiException.NotSignedIn(), FfiException.CleartextNotAllowed("x"), FfiException.Unsupported("x"))) {
            val end = DeleteRules.end(password, e) as DeleteEnd.Failed
            assertEquals(e.javaClass.simpleName, "legal.delete_failed", end.text.key)
        }
        for (e in lost + listOf(FfiException.TwoFactorInvalid(), FfiException.RateLimited(null), FfiException.NotConnected()) + Refusal.entries.map { FfiException.Refused(it) }) {
            for (c in DeletionConfirm.entries) {
                val end = DeleteRules.end(c, e) as DeleteEnd.Failed
                assertResolvable(end.text)
                assertResolvable(end.notice)
                assertFalse("the server's text", allTexts(end.text).any { it.contains("SERVER-TEXT") })
            }
        }
    }

    @Test
    fun theWarningNamesTheRoomsTheServerNamed() {
        val owner = text("legal.delete_last_owner")
        fun taken(rooms: Any) = text("legal.delete_rooms_new_owner", "rooms" to rooms)
        fun removed(rooms: Any) = text("legal.delete_rooms_removed", "rooms" to rooms)
        fun lines(rooms: OwnerRooms, vararg expected: LocalizedText) {
            val lines = DeleteRules.ownerLines(rooms)
            assertEquals(expected.toList(), lines)
            lines.forEach(::assertResolvable)
        }
        val twenty = (1..20).map { "room$it" }
        // Many handed over do not hide the ones deleted: each list has its own rest.
        lines(
            OwnerRooms(newOwner = twenty, moreNewOwner = 5, removed = listOf("x", "y")),
            owner,
            taken(text("mobile.delete.more_rooms", "rooms" to twenty.joinToString(", "), "count" to 5L)),
            removed("x, y"),
        )
        // A deleted room without a name to show is still said.
        lines(OwnerRooms(moreRemoved = 1), owner, removed(text("mobile.delete.unnamed_rooms", "count" to 1L)))
        lines(OwnerRooms(newOwner = listOf("a"), moreRemoved = 1), owner, taken("a"), removed(text("mobile.delete.unnamed_rooms", "count" to 1L)))
        lines(OwnerRooms(moreNewOwner = 2), owner, taken(text("mobile.delete.unnamed_rooms", "count" to 2L)))
        // None told: that each may be deleted.
        lines(OwnerRooms(), owner, text("mobile.delete.rooms_not_named"))
        // The facade's record: each count stays with its list.
        assertEquals(DeleteEnd.LastOwner(asked), DeleteRules.end(rooms))
        assertEquals(DeleteEnd.LastOwner(OwnerRooms()), DeleteRules.end(DeletionOutcome.LastOwner(emptyList(), 0u, emptyList(), 0u)))
    }

    @Test
    fun theReasonWhyTheButtonIsOff() {
        val s = open(secret = MARK)
        val ready = ProfileState(open = true, profile = ownProfile())
        assertNull(DeleteRules.heldBack(s, ready))
        val offline = text("mobile.invite.not_connected")
        assertEquals(offline, DeleteRules.heldBack(s, ready.copy(connected = false)))
        assertEquals(offline, DeleteRules.heldBack(s, ready.copy(profile = ownProfile(canSend = false))))
        assertEquals(offline, DeleteRules.heldBack(s, ready.copy(profile = null)))
        assertNull(DeleteRules.heldBack(s, ready.copy(profile = null, loading = true)))
        val why = text("mobile.error.not_signed_in")
        assertEquals(why, DeleteRules.heldBack(s, ready.copy(profile = null, readFailure = why)))
        for (w in ProfileWrite.entries) {
            val line = DeleteRules.heldBack(s, ready.copy(busy = w))
            assertEquals(CredentialRules.busyText(w), line)
            assertResolvable(line!!)
            assertNull(DeleteRules.heldBack(s.copy(sending = true), ready.copy(busy = w)))
        }
        // Switched off while the sheet is open: it says only that, once its call has ended.
        val off = ready.copy(profile = ownProfile(deletion = AccountDeletion(false, DeletionConfirm.PASSWORD)))
        assertTrue(DeleteRules.switchedOff(s, off))
        assertFalse(DeleteRules.switchedOff(s.copy(sending = true), off))
        assertFalse(DeleteRules.switchedOff(s, ready))
        assertFalse(DeleteRules.switchedOff(s, ready.copy(profile = null)))
    }

    @Test
    fun theLoginScreenSaysTheDeletionAndNothingElse() {
        val flags = listOf(false, true)
        for (r in listOf(null) + SignedOutReason.entries) for (unsure in flags) for (reset in flags) {
            for (running in flags) assertEquals(text("legal.delete_done"), DeleteRules.signedOutLine(true, running, unsure, r, reset))
            // The session ended before the answer: that it is awaited, not the reason.
            assertEquals(text("mobile.delete.running"), DeleteRules.signedOutLine(false, true, unsure, r, reset))
            // An outcome not known and a session the server ended; the person's own sign-out says nothing.
            val otherwise = KeyRules.signedOutLine(r, reset)
            val expected = if (unsure && r != null && !reset) text("mobile.delete.signed_out") else otherwise
            assertEquals(expected, DeleteRules.signedOutLine(false, false, unsure, r, reset))
        }
        assertNull(DeleteRules.signedOutLine(false, false, true, null, false))
        for (k in listOf("legal.delete_done", "mobile.delete.running", "mobile.delete.signed_out")) assertResolvable(text(k))
        val ids = listOf("a", "b")
        assertTrue(DeleteRules.showsLogin(NavState(selected = "a"), ids, "a"))
        assertTrue(DeleteRules.showsLogin(NavState(), ids, "a"))
        assertFalse(DeleteRules.showsLogin(NavState(selected = "b"), ids, "a"))
        assertFalse(DeleteRules.showsLogin(NavState(selected = "a", diagnostics = true), ids, "a"))
    }

    @Test
    fun onlyAConfirmedDeletionEndsTheDoubt() {
        fun end(e: Throwable, c: DeletionConfirm = DeletionConfirm.PASSWORD) = DeleteRules.end(c, e)
        for (before in listOf(false, true)) {
            for (e in listOf(FfiException.Timeout(), FfiException.Unauthorized(AuthRejection.OTHER))) assertTrue(DeleteRules.unsure(before, end(e)))
            assertFalse(DeleteRules.unsure(before, DeleteEnd.Deleted))
            // Nothing sent, nothing said of the account, or the user still there at that moment only:
            // an earlier deletion may go on.
            val silent = DeletionConfirm.entries.map { end(FfiException.TwoFactorInvalid(), it) } + DeleteEnd.LastOwner(asked) + listOf(FfiException.NotConnected(), FfiException.RateLimited(null), FfiException.Certificate("x"), FfiException.Refused(Refusal.OTHER), FfiException.Refused(Refusal.NOT_ALLOWED)).map { end(it) } +
                DeletionConfirm.entries.map { end(FfiException.InvalidArgument("x"), it) } + DeleteEnd.Stopped
            for (e in silent) assertEquals(e.toString(), before, DeleteRules.unsure(before, e))
        }
    }

    @Test
    fun nothingTypedAndNoRoomIsWrittenOut() {
        val s = open(secret = MARK).copy(owner = OwnerRooms(listOf("ROOM-MARK"), 1, listOf("ROOM-MARK"), 1))
        for (t in listOf(s.toString(), s.owner.toString(), DeleteEnd.LastOwner(s.owner!!).toString())) {
            assertFalse("a secret in a toString", t.contains(MARK))
            assertFalse("a room in a toString", t.contains("ROOM-MARK"))
        }
    }

    // The model.

    @Test
    fun aDeletionSendsOnceAndClosesTheSheet() = runBlocking<Unit> {
        val (p, m) = models()
        m.submit(relinquish = false)
        m.open(DeletionConfirm.PASSWORD)
        m.submit(relinquish = false)
        assertTrue("nothing typed, nothing sent", sent.isEmpty())
        assertTrue(m.type(MARK))
        val g = CompletableDeferred<Unit>().also { gate = it }
        m.submit(relinquish = false)
        // A second tap, and any other write of the screen, find the call under way.
        m.submit(relinquish = false)
        waitUntil("sent") { sent.size == 1 }
        m.submit(relinquish = false)
        assertTrue(m.state.value.sending && m.running.value)
        assertEquals(ProfileWrite.DELETE, p.state.value.busy)
        assertFalse(p.takesATap())
        assertFalse("typed while it runs", m.type("other"))
        m.cancel()
        assertTrue("cancel closed a sheet whose call runs", m.state.value.open)
        g.complete(Unit)
        ended(m)
        assertEquals(1, sent.size)
        same("the secret", MARK, sent.single().secret)
        assertFalse(sent.single().relinquish)
        same("the closed sheet", DeletionState(visit = 1), m.state.value)
        assertEquals(1, deleted.get())
        assertNull(p.state.value.busy)
        assertTrue("said by the deletion's own path only", posted.isEmpty())
    }

    @Test
    fun aWrongConfirmationIsSaidAtTheField() = runBlocking<Unit> {
        val (p, m) = models()
        answer = { throw FfiException.TwoFactorInvalid() }
        for (c in DeletionConfirm.entries) {
            openFor(p, m, c)
            m.type(MARK)
            m.submit(relinquish = false)
            ended(m)
            val s = m.state.value
            assertEquals(if (c == DeletionConfirm.PASSWORD) "legal.delete_wrong_password" else "legal.delete_wrong_username", s.error?.key)
            assertNull(s.said)
            same("the field", if (c == DeletionConfirm.PASSWORD) "" else MARK, s.secret)
            m.type("x")
            assertNull(m.state.value.error)
            m.close()
        }
        assertTrue(posted.isEmpty())
    }

    @Test
    fun aUserNameInAnotherLetterCaseGoesAsTheServerSpellsIt() = runBlocking<Unit> {
        val (p, m) = models()
        answer = { throw FfiException.TwoFactorInvalid() }
        suspend fun sentFor(confirm: DeletionConfirm, typed: String): String {
            openFor(p, m, confirm)
            m.type(typed)
            m.submit(relinquish = false)
            ended(m)
            m.close()
            return sent.last().secret
        }
        assertEquals("alice", sentFor(DeletionConfirm.USERNAME, "ALice"))
        assertEquals("another name is the server's to refuse", "ALicia", sentFor(DeletionConfirm.USERNAME, "ALicia"))
        assertEquals("a password is sent as typed", "ALice", sentFor(DeletionConfirm.PASSWORD, "ALice"))
        assertEquals("x", DeleteRules.confirmation(DeletionConfirm.USERNAME, "x", null))
        assertEquals("Alice.B", DeleteRules.confirmation(DeletionConfirm.USERNAME, " alice.b ", "Alice.B"))
        assertEquals(" alice ", DeleteRules.confirmation(DeletionConfirm.USERNAME, " alice ", "Alice.B"))
        assertEquals(" Alice.B ", DeleteRules.confirmation(DeletionConfirm.PASSWORD, " Alice.B ", "Alice.B"))
    }

    @Test
    fun aWrongConfirmationAsksForWhatConfirmsNow() = runBlocking<Unit> {
        val (_, m) = models()
        val following = scope.launch { m.followProfile() }
        m.open(DeletionConfirm.PASSWORD)
        assertTrue(m.type(MARK, DeletionConfirm.PASSWORD))
        // The person has no password after all: the profile read after the refusal says so.
        answer = {
            current = ownProfile(deletion = AccountDeletion(true, DeletionConfirm.USERNAME))
            throw FfiException.TwoFactorInvalid()
        }
        val before = reads.get()
        m.submit(relinquish = false)
        ended(m)
        m.state.await("the user name is asked for") { it.confirm == DeletionConfirm.USERNAME }
        assertEquals(before + 1, reads.get())
        same("the emptied sheet", DeletionState(open = true, visit = 1, confirm = DeletionConfirm.USERNAME), m.state.value)
        // A keystroke of the password's field does not land in the plain one.
        assertFalse(m.type(MARK, DeletionConfirm.PASSWORD))
        assertTrue(m.type("alice", DeletionConfirm.USERNAME))
        answer = { DeletionOutcome.Deleted }
        m.submit(relinquish = false)
        ended(m)
        same("the user name sent", "alice", sent.last().secret)
        following.cancel()
    }

    @Test
    fun theFieldFollowsAProfileThatArrivesUnderTheOpenSheet() = runBlocking<Unit> {
        val (p, m) = models()
        val following = scope.launch { m.followProfile() }
        m.open(DeletionConfirm.PASSWORD)
        m.type(MARK)
        // The same answer again keeps what was typed.
        val before = reads.get()
        p.stateChanged()
        waitUntil("read again") { reads.get() > before }
        holds("what was typed went") { m.state.value.secret == MARK }
        current = ownProfile(deletion = AccountDeletion(true, DeletionConfirm.USERNAME))
        p.stateChanged()
        val s = m.state.await("the user name is asked for") { it.confirm == DeletionConfirm.USERNAME }
        same("the password", "", s.secret)
        assertTrue(s.open)
        // While a call runs the sheet waits for its answer.
        val g = CompletableDeferred<Unit>().also { gate = it }
        answer = { rooms }
        m.type("alice")
        m.submit(relinquish = false)
        current = ownProfile()
        p.stateChanged()
        p.state.await("the profile changed back") { it.profile?.deletion?.confirm == DeletionConfirm.PASSWORD }
        holds("the sheet changed under its call") { m.state.value.confirm == DeletionConfirm.USERNAME }
        g.complete(Unit)
        ended(m)
        same("the emptied sheet", DeletionState(open = true, visit = 1), m.state.value)
        following.cancel()
    }

    @Test
    fun switchedOffMeanwhileReadsTheProfileAgain() = runBlocking<Unit> {
        val (p, m) = models()
        val before = reads.get()
        answer = {
            current = ownProfile(deletion = AccountDeletion(false, DeletionConfirm.PASSWORD))
            throw FfiException.Refused(Refusal.NOT_ALLOWED)
        }
        m.open(DeletionConfirm.PASSWORD)
        m.type(MARK)
        m.submit(relinquish = false)
        ended(m)
        assertEquals("legal.delete_not_allowed", m.state.value.said?.key)
        p.state.await("the part follows") { it.profile?.deletion?.allowed == false }
        assertTrue(reads.get() > before)
        assertTrue(DeleteRules.switchedOff(m.state.value, p.state.value))
    }

    @Test
    fun aLastOwnerIsAskedAgainAndTheSameTextIsSent() = runBlocking<Unit> {
        val (_, m) = models()
        answer = { rooms }
        m.open(DeletionConfirm.PASSWORD)
        m.type(MARK)
        m.submit(relinquish = false)
        ended(m)
        assertEquals(asked, m.state.value.owner)
        assertFalse("edited under the warning", m.type("other"))
        // A second tap on "Delete account", drawn before the warning came, does not agree to it.
        m.submit(relinquish = false)
        assertFalse(m.running.value)
        assertEquals(1, sent.size)
        assertEquals(asked, m.state.value.owner)
        // A failure that keeps the text keeps the warning.
        answer = { throw FfiException.NotConnected() }
        m.submit(relinquish = true)
        ended(m)
        assertTrue(m.state.value.owner != null)
        assertEquals("mobile.admin.not_connected", m.state.value.said?.key)
        answer = { DeletionOutcome.Deleted }
        m.submit(relinquish = true)
        ended(m)
        assertEquals(listOf(false, true, true), sent.map { it.relinquish })
        assertTrue("another text was sent", sent.all { it.secret == MARK })
        same("the closed sheet", DeletionState(visit = 1), m.state.value)
        assertEquals(1, deleted.get())
    }

    @Test
    fun cancelLeavesTheWarningThenTheSheet() = runBlocking<Unit> {
        val (p, m) = models()
        answer = { rooms }
        openFor(p, m, DeletionConfirm.USERNAME)
        m.type("alice")
        m.submit(relinquish = false)
        ended(m)
        m.cancel()
        same("the first state again", DeletionState(open = true, visit = 1, confirm = DeletionConfirm.USERNAME), m.state.value)
        m.type("alice")
        // A tap on "Delete anyway" of the warning that went: nothing agrees to rooms not shown.
        m.submit(relinquish = true)
        assertFalse(m.running.value)
        assertEquals(1, sent.size)
        m.submit(relinquish = false)
        ended(m)
        assertEquals("the relinquish was not confirmed", listOf(false, false), sent.map { it.relinquish })
        m.cancel()
        m.cancel()
        assertFalse(m.state.value.open)
        assertEquals(0, deleted.get())
    }

    @Test
    fun anUnknownAnswerSaysSoAndIsNotSentAgain() = runBlocking<Unit> {
        val (p, m) = models()
        for (e in listOf(FfiException.Timeout(), FfiException.Unauthorized(AuthRejection.OTHER))) {
            sent.clear()
            answer = { throw e }
            openFor(p, m, DeletionConfirm.USERNAME)
            m.type("alice")
            m.submit(relinquish = false)
            ended(m)
            assertEquals("mobile.delete.unknown", m.state.value.said?.key)
            same("the field", "", m.state.value.secret)
            holds("sent again") { sent.size == 1 }
            m.close()
        }
        // The person may try again; under the warning too the text went, so the field is back.
        answer = { rooms }
        openFor(p, m, DeletionConfirm.PASSWORD)
        m.type(MARK)
        m.submit(relinquish = false)
        ended(m)
        answer = { throw FfiException.Network("x") }
        m.submit(relinquish = true)
        ended(m)
        assertNull(m.state.value.owner)
        assertTrue(m.type(MARK))
        assertEquals(0, deleted.get())
    }

    @Test
    fun theBackgroundEmptiesAPasswordAndKeepsTheSheet() = runBlocking<Unit> {
        val (p, m) = models()
        m.background()
        same("a closed sheet", DeletionState(), m.state.value)
        m.open(DeletionConfirm.PASSWORD)
        m.type(MARK)
        m.background()
        same("the sheet", DeletionState(open = true, visit = 1, hidden = 1, cleared = true), m.state.value)
        // Under the warning: its button would have nothing to send.
        answer = { rooms }
        m.type(MARK)
        assertFalse("still said after a letter", m.state.value.cleared)
        m.submit(relinquish = false)
        ended(m)
        m.background()
        assertTrue("not said", m.state.value.cleared)
        assertNull(m.state.value.owner)
        same("the password", "", m.state.value.secret)
        assertEquals("legal.delete_last_owner", m.state.value.said?.key)
        // Back in the app and asked again: the warning is there again, not held back for good.
        m.type(MARK)
        m.submit(relinquish = false)
        ended(m)
        assertEquals(asked, m.state.value.owner)
        m.cancel()
        // While the call runs: it goes on, and a last owner's answer asks for the password again.
        val g = CompletableDeferred<Unit>().also { gate = it }
        m.type(MARK)
        m.submit(relinquish = false)
        m.background()
        assertTrue(m.state.value.sending)
        same("the password", "", m.state.value.secret)
        g.complete(Unit)
        ended(m)
        assertNull(m.state.value.owner)
        assertEquals("legal.delete_last_owner", m.state.value.said?.key)
        m.close()
        // A user name is no secret: it stays, but not the warning (the rooms may be others by then).
        gate = null
        openFor(p, m, DeletionConfirm.USERNAME)
        m.type("alice")
        m.submit(relinquish = false)
        ended(m)
        m.background()
        assertFalse("nothing was emptied", m.state.value.cleared)
        same("the user name", "alice", m.state.value.secret)
        assertNull(m.state.value.owner)
        assertEquals("legal.delete_last_owner", m.state.value.said?.key)
        // Nor does a warning wait for the person whose answer came while they were away.
        val g2 = CompletableDeferred<Unit>().also { gate = it }
        m.submit(relinquish = false)
        m.background()
        g2.complete(Unit)
        ended(m)
        same("the user name", "alice", m.state.value.secret)
        assertNull(m.state.value.owner)
        assertEquals("legal.delete_last_owner", m.state.value.said?.key)
        assertTrue("the rooms were given up unseen", sent.none { it.relinquish })
    }

    @Test
    fun aClosedSheetsCallGoesOnAndItsEndIsSaid() = runBlocking<Unit> {
        val (_, m) = models()
        suspend fun closedDuring(a: () -> DeletionOutcome) {
            posted.clear()
            answer = a
            val g = CompletableDeferred<Unit>().also { gate = it }
            m.open(DeletionConfirm.PASSWORD)
            m.type(MARK)
            m.submit(relinquish = false)
            m.close()
            assertTrue("what was typed stayed", m.state.value.secret.isEmpty())
            // No second sheet while it runs.
            m.open(DeletionConfirm.PASSWORD)
            assertFalse(m.state.value.open)
            g.complete(Unit)
            ended(m)
            assertFalse(m.state.value.open)
        }
        closedDuring { throw FfiException.TwoFactorInvalid() }
        assertEquals(listOf(text("legal.delete_failed", "error" to text("legal.delete_wrong_password"))), posted.toList())
        closedDuring { rooms }
        assertEquals(listOf(text("legal.delete_failed", "error" to text("legal.delete_last_owner"))), posted.toList())
        posted.forEach(::assertResolvable)
        closedDuring { throw FfiException.Network("x") }
        assertEquals(listOf(text("mobile.delete.unknown")), posted.toList())
        closedDuring { throw FfiException.AccountStopped() }
        assertTrue(posted.isEmpty())
        assertEquals(0, deleted.get())
        // The login screen says it: no notice beside it.
        told = true
        closedDuring { throw FfiException.Network("x") }
        assertTrue(posted.isEmpty())
        assertEquals("every end but the deletion", 5, ends.size)
        closedDuring { DeletionOutcome.Deleted }
        assertTrue(posted.isEmpty())
        assertEquals(1, deleted.get())
        assertEquals(5, ends.size)
    }

    @Test
    fun aRemovedServerClosesTheSheetSilently() = runBlocking<Unit> {
        val (_, m) = models()
        answer = { throw FfiException.AccountStopped() }
        m.open(DeletionConfirm.PASSWORD)
        m.type(MARK)
        m.submit(relinquish = false)
        ended(m)
        same("the closed sheet", DeletionState(visit = 1), m.state.value)
        assertTrue(posted.isEmpty())
    }

    @Test
    fun anotherWriteHoldsTheDeletionBack() = runBlocking<Unit> {
        val (p, m) = models()
        m.open(DeletionConfirm.PASSWORD)
        m.type(MARK)
        assertTrue(p.beginCredential(ProfileWrite.SAVE))
        m.submit(relinquish = false)
        p.endCredential(ProfileWrite.SAVE, null)
        p.connected(false)
        m.submit(relinquish = false)
        assertFalse(m.running.value)
        assertTrue(sent.isEmpty())
        same("the password", MARK, m.state.value.secret)
    }

    @Test
    fun noSecretInAStateALogOrANotice() = runBlocking<Unit> {
        val (_, m) = models()
        for (a in listOf<() -> DeletionOutcome>({ rooms }, { throw FfiException.TwoFactorInvalid() }, { throw FfiException.Server(MARK) }, { DeletionOutcome.Deleted })) {
            answer = a
            m.open(DeletionConfirm.PASSWORD)
            m.type(MARK)
            assertFalse("a secret in a toString", m.toString().contains(MARK))
            m.submit(relinquish = false)
            m.close()
            ended(m)
        }
        for (l in logs) assertFalse("a secret in a log line", l.contains(MARK))
        for (t in posted) assertFalse("a secret in a notice", allTexts(t).any { it.contains(MARK) })
    }

    // The sheet's source.

    private fun file(path: String): File {
        val p = "src/main/kotlin/io/github/sokolcloud/rustket/$path"
        return listOf(File(p), File("app/$p")).firstOrNull { it.isFile } ?: error("$p not found")
    }

    @Test
    fun theSheetSavesNothingAndIsASecureWindow() {
        val sheet = file("ui/DeleteAccountSheet.kt")
        val code = SourceGuard.stripComments(sheet.readText())
        assertTrue(code.contains("securePolicy = SecureFlagPolicy.SecureOn"))
        assertTrue(code.contains(".secretText(state, hidden = !shown)"))
        for (banned in listOf("rememberSaveable", "rememberTextFieldState", "Saver", "SavedStateHandle", "Log.", "Clipboard", "println(")) {
            assertFalse("$banned in the deletion's sheet", code.contains(banned))
        }
        // `rememberReaderStop`: a place on screen for a screen reader, without a text.
        val remembers = setOf("remember", "rememberScrollState", "rememberSheetState", "rememberReaderStop")
        val called = Regex("""\b(remember\w*)\s*[({]""").findAll(code).map { it.groupValues[1] }.toSet()
        assertTrue("remember calls outside the allowed list: ${called - remembers}", (called - remembers).isEmpty())
        val (saving, target) = SourceGuard.savingFunctions(File(sheet.path.substringBefore("io${File.separator}github")))
        val used = Regex("""\b(\w+)\s*[({]""").findAll(code).map { target(sheet, it.groupValues[1]) }.toSet()
        assertTrue("the sheet calls functions that save: ${used intersect saving}", (used intersect saving).isEmpty())
        // Only the two buttons delete, and the one that gives rooms up asks its gate at the tap.
        val submits = Regex("""model::submit|model\.submit\([^)]*\)""").findAll(code).map { it.value }.toList()
        assertEquals(listOf("model.submit(relinquish = false)", "model.submit(relinquish = true)"), submits)
        assertTrue(code.contains("if (gate.acceptEnabled(s.visit.toULong(), core.clock())) model.submit(relinquish = true)"))
        assertTrue(code.contains("canSubmit && gate.acceptEnabled(s.visit.toULong(), now)"))
        val warned = code.substring(code.indexOf("if (rooms == null) {"))
        assertTrue("the gate outlives its warning", warned.indexOf("} else {") < warned.indexOf("val gate = remember { ConfirmGate() }"))
        assertEquals(1, Regex("ConfirmGate\\(").findAll(code).count())
        // The warning's buttons are not in the first state's row, whose end is where "Delete account"
        // was tapped: "Delete anyway", then "Cancel", each on a line of its own at the start.
        val row = code.indexOf("Buttons(s, cancel, onCancel = model::cancel) {")
        val other = code.indexOf("} else {", row)
        val anyway = code.indexOf("str(R.string.legal_delete_anyway)")
        assertTrue(code.indexOf("if (rooms == null) {") in 0 until row)
        assertTrue("\"Delete anyway\" is in the row of \"Delete account\"", other in 0 until anyway)
        assertTrue(anyway < code.indexOf("CancelButton(s, cancel, onClick = model::cancel)"))
        // The server and the user are named in every state: before the switched-off branch and the warning.
        val off = code.indexOf("            if (off) {")
        assertTrue(code.contains("val off = DeleteRules.switchedOff(s, screen)"))
        for (line in listOf("str(R.string.mobile_confirm_server, entry.info.url)", "str(R.string.mobile_confirm_username, it)")) {
            assertTrue(line, code.indexOf(line) in 0 until off)
        }
        // Switched off, also under the warning: one tap on Cancel closes.
        assertTrue(code.substring(off, code.indexOf("return@Column")).contains("onCancel = model::close"))
        // The buttons do not touch when they wrap.
        assertTrue(code.contains("verticalArrangement = Arrangement.spacedBy(8.dp),\n        modifier = Modifier.fillMaxWidth(),"))
        // The whole sheet scrolls, its warning too, which is shown from its start.
        assertTrue(code.contains(".verticalScroll(scroll)"))
        assertTrue(code.contains("LaunchedEffect(warned) { if (warned) scroll.scrollTo(0) }"))
        // Touches where "Delete anyway" stands put it off, also while it is disabled.
        val holds = code.indexOf("Column(Modifier.fillMaxWidth().touchesRestart(gate, core.clock)")
        assertTrue(holds in other until anyway)
        assertTrue(file("ui/Dialogs.kt").readText().contains("awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Initial)"))
    }

    @Test
    fun theProfileShowsThePartAlsoWhereItIsNotAllowed() {
        val code = SourceGuard.stripComments(file("ui/ProfileScreen.kt").readText())
        val part = code.substring(code.indexOf("private fun DeletePart("))
        assertTrue(part.indexOf("R.string.legal_delete_title") < part.indexOf("if (profile.deletion.allowed) {"))
        // A closed sheet's call is said where the person looks: over the button, not past the screen's end.
        assertTrue(part.indexOf("Progress(str(R.string.mobile_delete_running)") in 0 until part.indexOf("if (profile.deletion.allowed) {"))
        assertTrue(part.indexOf("} else {") < part.indexOf("R.string.legal_delete_not_allowed"))
        assertTrue(code.contains("DeleteAccountSheet(core, entry)"))
    }

    private companion object {
        const val MARK = "SECRET-MARK"
    }
}
