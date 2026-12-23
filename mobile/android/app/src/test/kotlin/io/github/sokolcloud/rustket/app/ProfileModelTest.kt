package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.cancelAndAwait
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.FieldError
import io.github.sokolcloud.rustket.ffi.FieldState
import io.github.sokolcloud.rustket.ffi.FileToSend
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.OwnProfile
import io.github.sokolcloud.rustket.ffi.ProfileCheck
import io.github.sokolcloud.rustket.ffi.ProfileEdits
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.waitUntil
import java.io.ByteArrayInputStream
import java.io.File
import java.io.InputStream
import java.nio.file.Files
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.job
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * The profile screen's model over a fake facade: the field states, the check per change, Save
 * exactly when allowed, one write at a time across save and the two avatar writes, each outcome's
 * sentence, the unknown answer keeping the edits and sending nothing again, no call from a
 * rotation or a restored model, a profile changed underneath, the rate limit, the picked picture
 * over the limit refused before any call, the copy deleted after each answer, `avatar.change`,
 * `NotSignedIn` and `NotConnected`, and a late answer after the screen closed.
 */
class ProfileModelTest {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val appScope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val root: File = Files.createTempDirectory("profile-model").toFile()
    private val calls = CopyOnWriteArrayList<String>()
    private val checks = CopyOnWriteArrayList<ProfileEdits>()
    private val sentFiles = CopyOnWriteArrayList<FileToSend>()
    private val fileThereAtCall = CopyOnWriteArrayList<Boolean>()
    private val answered = AtomicInteger()
    private val reads = AtomicInteger()
    private val posted = CopyOnWriteArrayList<LocalizedText>()
    private val logs = CopyOnWriteArrayList<String>()
    @Volatile private var current: OwnProfile = ownProfile()
    @Volatile private var readError: FfiException? = null
    @Volatile private var answer: () -> Unit = {}
    @Volatile private var gate: CompletableDeferred<Unit>? = null
    @Volatile private var readGate: CompletableDeferred<Unit>? = null
    @Volatile private var readAnswer: OwnProfile? = null
    private val readsDone = AtomicInteger()

    @After
    fun stop() {
        scope.cancelAndAwait()
        appScope.cancelAndAwait()
        root.deleteRecursively()
    }

    private val fake = object : ProfileCalls {
        override suspend fun profile(): OwnProfile {
            reads.incrementAndGet()
            try {
                // What this read answers is taken when it is asked.
                val answer = readAnswer ?: current
                readGate?.await()
                readError?.let { throw it }
                return answer
            } finally {
                readsDone.incrementAndGet()
            }
        }

        // The facade's rules, as far as these tests need them.
        override fun check(edits: ProfileEdits): ProfileCheck {
            checks += edits
            readError?.let { throw it }
            val name = edits.name?.let { if (it.isBlank()) FieldError.Required else if (it.contains('<')) FieldError.NameChars else null }
            val nickname = edits.nickname?.let { if (it.trim().length > 120) FieldError.TooLong(120u) else null }
            return ProfileCheck(name, nickname, null, edits.name != null || edits.nickname != null || edits.bio != null)
        }

        private suspend fun call(what: String) {
            calls += what
            try {
                gate?.await()
                answer()
            } finally {
                answered.incrementAndGet()
            }
        }

        override suspend fun save(edits: ProfileEdits): OwnProfile {
            call("save ${edits.name}|${edits.nickname}|${edits.bio}")
            current = current.copy(
                name = edits.name?.let { current.name.copy(value = it) } ?: current.name,
                nickname = edits.nickname?.let { current.nickname.copy(value = it) } ?: current.nickname,
                bio = edits.bio?.let { current.bio.copy(value = it) } ?: current.bio,
            )
            return current
        }

        override suspend fun setAvatar(file: FileToSend) {
            sentFiles += file
            fileThereAtCall += File(file.path).isFile
            call("avatar")
        }

        override suspend fun resetAvatar() = call("reset")
    }

    private fun model() = ProfileModel(
        fake,
        CoroutineScope(scope.coroutineContext + SupervisorJob(scope.coroutineContext.job)),
        appScope,
        stage = { item, max -> Staging.stage(root, item, max, { null }, { true }, Staging.AVATAR_PREFIX) },
        dropCopy = { it.dir.deleteRecursively() },
        post = { posted += it },
        log = { logs += it },
    )

    private class Picked(val bytes: ByteArray, val claimed: Long? = null) : PickedItem {
        override fun describe() = PickedMeta("me.png", "image/png", claimed)

        override fun open(): InputStream = ByteArrayInputStream(bytes)
    }

    private suspend fun opened(m: ProfileModel): ProfileState {
        m.open()
        return m.state.await("profile read") { it.open && !it.loading && (it.profile != null || it.readFailure != null) }
    }

    /** The [n]th answer is in and the model shows it. */
    private suspend fun answered(m: ProfileModel, n: Int): ProfileState {
        waitUntil("answer $n") { answered.get() == n }
        return m.state.await("idle") { it.busy == null }
    }

    private fun copies(): List<File> = root.listFiles().orEmpty().toList()

    @Test
    fun eachFieldStateTakesTypingAsDecided() = runBlocking<Unit> {
        current = ownProfile(nameState = FieldState.LOCKED, bioState = FieldState.CUT)
        val m = model()
        opened(m)
        m.type(ProfileInput.NAME, "Bob")
        m.type(ProfileInput.BIO, "new bio")
        // Locked and cut fields take nothing: no edit, nothing checked for them.
        assertEquals(ProfileForm(), m.state.value.form)
        m.type(ProfileInput.NICKNAME, "bobby")
        assertEquals(ProfileForm(nickname = "bobby"), m.state.value.form)
        assertEquals(ProfileEdits(null, "bobby", null), checks.last())
    }

    @Test
    fun theCheckRunsOnEveryChangeAndItsErrorsShow() = runBlocking<Unit> {
        val m = model()
        val s0 = opened(m)
        // Read: checked once with nothing touched; nothing to save.
        assertEquals(ProfileEdits(null, null, null), checks.single())
        assertFalse(ProfileRules.canSave(s0.check, s0.busy != null))
        m.type(ProfileInput.NAME, "")
        assertEquals(FieldError.Required, m.state.value.check?.name)
        assertFalse(ProfileRules.canSave(m.state.value.check, false))
        m.type(ProfileInput.NAME, "A<b")
        assertEquals(FieldError.NameChars, m.state.value.check?.name)
        m.type(ProfileInput.NAME, "Ab")
        m.type(ProfileInput.NICKNAME, "n".repeat(121))
        assertNull(m.state.value.check?.name)
        assertEquals(FieldError.TooLong(120u), m.state.value.check?.nickname)
        m.type(ProfileInput.NICKNAME, "n")
        assertTrue(ProfileRules.canSave(m.state.value.check, false))
        // One check per change, with the touched fields only.
        assertEquals(6, checks.size)
        assertEquals(ProfileEdits("Ab", "n", null), checks.last())
        // Save is not offered while nothing differs; nothing is sent then.
        m.discard()
        m.save()
        assertTrue(calls.isEmpty())
    }

    @Test
    fun aSaveSendsTheTouchedFieldsOnceAndShowsTheAnswer() = runBlocking<Unit> {
        val m = model()
        opened(m)
        m.type(ProfileInput.NICKNAME, "bob")
        gate = CompletableDeferred()
        m.save()
        waitUntil("the call") { calls.size == 1 }
        assertEquals(ProfileWrite.SAVE, m.state.value.busy)
        assertFalse(m.takesATap())
        // Meanwhile nothing else is taken: no typing (the field shows the model's text again), no
        // second save, no avatar write.
        m.type(ProfileInput.NAME, "X")
        assertEquals(ProfileForm(nickname = "bob"), m.state.value.form)
        m.save()
        m.resetAvatar()
        m.pickAvatar(Picked(byteArrayOf(1, 2, 3)))
        assertFalse(m.holdLeave())
        gate!!.complete(Unit)
        val s = answered(m, 1)
        assertEquals(listOf("save null|bob|null"), calls)
        assertEquals("bob", s.profile!!.nickname.value)
        assertEquals(ProfileForm(), s.form)
        assertEquals("account.saved", s.said!!.text.key)
        assertFalse(s.said!!.error)
        assertTrue(copies().isEmpty())
    }

    @Test
    fun oneWriteAtATimeAcrossTheAvatarWrites() = runBlocking<Unit> {
        val m = model()
        opened(m)
        gate = CompletableDeferred()
        m.resetAvatar()
        waitUntil("the call") { calls.size == 1 }
        assertEquals(ProfileWrite.RESET, m.state.value.busy)
        m.resetAvatar()
        m.pickAvatar(Picked(byteArrayOf(1)))
        m.type(ProfileInput.NICKNAME, "x")
        m.save()
        gate!!.complete(Unit)
        val s = answered(m, 1)
        assertEquals(listOf("reset"), calls)
        assertEquals("account.avatar_reset_done", s.said!!.text.key)
        // The next tap is taken again.
        gate = null
        m.pickAvatar(Picked(byteArrayOf(1, 2)))
        val s2 = answered(m, 2)
        assertEquals(listOf("reset", "avatar"), calls)
        assertEquals("account.avatar_updated", s2.said!!.text.key)
    }

    @Test
    fun anUnknownAnswerKeepsTheEditsAndSendsNothingAgain() = runBlocking<Unit> {
        val m = model()
        opened(m)
        m.type(ProfileInput.BIO, "new")
        answer = { throw FfiException.Network("down") }
        gate = CompletableDeferred()
        m.save()
        waitUntil("the call") { calls.size == 1 }
        // Discard while the save runs: refused, so the unknown answer still has the edits to keep.
        m.discard()
        gate!!.complete(Unit)
        gate = null
        val s = answered(m, 1)
        assertEquals(ProfileForm(bio = "new"), s.form)
        assertEquals("mobile.profile.maybe_saved", s.said!!.text.key)
        assertTrue(s.said!!.unsure)
        // A rotation (the screen drawn again) and a state change send nothing.
        m.open()
        m.stateChanged()
        waitUntil("read again") { reads.get() >= 2 }
        m.state.await("read") { !it.loading }
        assertEquals(1, calls.size)
        // The avatar's too.
        answer = { throw FfiException.Timeout() }
        m.resetAvatar()
        val s2 = answered(m, 2)
        assertEquals("mobile.profile.avatar_maybe", s2.said!!.text.key)
        assertEquals(ProfileForm(bio = "new"), s2.form)
        assertEquals(2, calls.size)
        // No value in a log line.
        assertTrue(logs.none { it.contains("new") })
    }

    @Test
    fun aRestoredModelReadsAndSendsNothing() = runBlocking<Unit> {
        // After a process death the screen comes back: a new model, the stored profile, no edits, no call.
        val m = model()
        val s = opened(m)
        assertEquals(ProfileForm(), s.form)
        assertNull(s.said)
        assertNull(s.busy)
        assertEquals(1, reads.get())
        assertTrue(calls.isEmpty())
        // Closed and opened again (the screen left and opened): the edits are gone, nothing sent.
        m.type(ProfileInput.NAME, "Zed")
        m.close()
        val again = opened(m)
        assertEquals(ProfileForm(), again.form)
        assertTrue(calls.isEmpty())
    }

    @Test
    fun aProfileChangedUnderneathMovesTheUntouchedFieldsOnly() = runBlocking<Unit> {
        val m = model()
        opened(m)
        m.type(ProfileInput.NICKNAME, "mine")
        val before = checks.size
        current = ownProfile(name = "Alice B", nickname = "theirs", bio = "Other")
        m.stateChanged()
        val s = m.state.await("new profile") { it.profile?.name?.value == "Alice B" }
        assertEquals("Alice B", ProfileRules.shown(s.form, s.profile!!, ProfileInput.NAME))
        assertEquals("Other", ProfileRules.shown(s.form, s.profile!!, ProfileInput.BIO))
        assertEquals("mine", ProfileRules.shown(s.form, s.profile!!, ProfileInput.NICKNAME))
        // Checked again against the new profile.
        assertTrue(checks.size > before)
        assertEquals(ProfileEdits(null, "mine", null), checks.last())
        // A field that became locked under a touched edit: the check's error shows, Save is off.
        current = ownProfile(nicknameState = FieldState.LOCKED)
        m.stateChanged()
        m.state.await("locked") { it.profile?.nickname?.state == FieldState.LOCKED }
        assertEquals(ProfileForm(nickname = "mine"), m.state.value.form)
    }

    @Test
    fun aSecondSaveWithinTheMinuteShowsTheWait() = runBlocking<Unit> {
        val m = model()
        opened(m)
        m.type(ProfileInput.NAME, "One")
        m.save()
        answered(m, 1)
        m.type(ProfileInput.NAME, "Two")
        answer = { throw FfiException.RateLimited(41_500u) }
        m.save()
        val s = answered(m, 2)
        assertEquals("account.err_rate_limited", s.said!!.text.key)
        assertFalse(s.said!!.unsure)
        assertEquals(ProfileForm(name = "Two"), s.form)
        assertEquals(2, calls.size)
    }

    @Test
    fun eachRefusalSaysItsSentenceAndKeepsTheEdits() = runBlocking<Unit> {
        val m = model()
        opened(m)
        m.type(ProfileInput.NAME, "New")
        val cases = listOf(
            FfiException.Refused(Refusal.NOT_ALLOWED) to "admin.not_allowed",
            FfiException.Refused(Refusal.OTHER) to "mobile.refusal.other",
            FfiException.NotConnected() to "mobile.admin.not_connected",
            FfiException.Unsupported("x") to "mobile.status.unsupported",
        )
        cases.forEachIndexed { i, (e, key) ->
            answer = { throw e }
            m.save()
            val s = answered(m, i + 1)
            assertEquals(key, s.said!!.text.key)
            assertEquals(ProfileForm(name = "New"), s.form)
        }
        answer = { throw FfiException.Refused(Refusal.FILE_TYPE_NOT_ALLOWED) }
        m.pickAvatar(Picked(byteArrayOf(1)))
        assertEquals("mobile.profile.avatar_type", answered(m, cases.size + 1).said!!.text.key)
        // Said on the screen, not posted as well.
        assertTrue(posted.isEmpty())
    }

    @Test
    fun aPictureOverTheLimitIsRefusedBeforeAnyCallAndItsCopyDeleted() = runBlocking<Unit> {
        current = ownProfile(maxBytes = 10u)
        val m = model()
        opened(m)
        // Its size not said: the copy stops past the limit.
        m.pickAvatar(Picked(ByteArray(11)))
        val s = m.state.await("refused") { it.busy == null && it.said != null }
        assertEquals("account.avatar_too_large", s.said!!.text.key)
        assertTrue(calls.isEmpty())
        assertTrue(copies().isEmpty())
        // Said too large by the system: refused before the copy.
        m.pickAvatar(Picked(ByteArray(3), claimed = 11))
        m.state.await("refused again") { it.busy == null && it.said != null }
        assertTrue(calls.isEmpty())
        assertTrue(copies().isEmpty())
        // Exactly the limit: sent.
        m.pickAvatar(Picked(ByteArray(10)))
        answered(m, 1)
        assertEquals(listOf("avatar"), calls)
        assertTrue(copies().isEmpty())
    }

    @Test
    fun theCopyIsDeletedAfterEachAnswer() = runBlocking<Unit> {
        val m = model()
        opened(m)
        val answers = listOf<() -> Unit>({}, { throw FfiException.Refused(Refusal.FILE_EMPTY) }, { throw FfiException.Network("x") })
        answers.forEachIndexed { i, a ->
            answer = a
            gate = CompletableDeferred()
            m.pickAvatar(Picked(byteArrayOf(7, 8, 9)))
            waitUntil("call ${i + 1}") { calls.size == i + 1 }
            // While the call runs the copy is there, in a directory of its own.
            assertEquals(1, copies().size)
            assertTrue(copies().single().name.startsWith(Staging.AVATAR_PREFIX))
            gate!!.complete(Unit)
            answered(m, i + 1)
            assertTrue("copy ${i + 1} deleted", copies().isEmpty())
        }
        assertEquals(listOf(true, true, true), fileThereAtCall)
        // Sent as picked: its name and type.
        assertEquals("me.png", sentFiles.first().name)
        assertEquals("image/png", sentFiles.first().mime)
    }

    @Test
    fun withoutAvatarChangeNoAvatarWriteIsSent() = runBlocking<Unit> {
        current = ownProfile(avatarChange = false)
        val m = model()
        opened(m)
        m.pickAvatar(Picked(byteArrayOf(1)))
        m.resetAvatar()
        assertNull(m.state.value.busy)
        assertTrue(calls.isEmpty())
        assertTrue(copies().isEmpty())
    }

    @Test
    fun signedOutOrNoRecordYetOffersNothingToEdit() = runBlocking<Unit> {
        for ((e, key) in listOf(FfiException.NotSignedIn() to "mobile.error.not_signed_in", FfiException.NotConnected() to "mobile.invite.not_connected")) {
            readError = e
            val m = model()
            val s = opened(m)
            assertNull(s.profile)
            assertEquals(key, s.readFailure!!.key)
            assertFalse(m.takesATap())
            m.type(ProfileInput.NAME, "x")
            m.save()
            m.resetAvatar()
            assertEquals(ProfileForm(), m.state.value.form)
            assertTrue(calls.isEmpty())
        }
        // The record arrives: a state change reads it.
        readError = null
        val m = model()
        readError = FfiException.NotConnected()
        opened(m)
        readError = null
        m.stateChanged()
        m.state.await("profile") { it.profile != null && it.readFailure == null }
        assertTrue(m.takesATap())
        // Not able to send (suspended): nothing is taken.
        current = ownProfile(canSend = false)
        m.stateChanged()
        m.state.await("cannot send") { it.profile?.canSend == false }
        assertFalse(m.takesATap())
        m.resetAvatar()
        assertTrue(calls.isEmpty())
    }

    @Test
    fun leavingWithChangesAsksAndAnAnswerAfterLeavingIsPosted() = runBlocking<Unit> {
        val m = model()
        opened(m)
        assertFalse(m.holdLeave())
        m.type(ProfileInput.NAME, "Changed")
        assertTrue(m.holdLeave())
        assertTrue(m.state.value.asking)
        // Keep editing: nothing lost; no write takes a tap while asked.
        assertFalse(m.takesATap())
        assertFalse(m.answerDiscard(false))
        assertEquals(ProfileForm(name = "Changed"), m.state.value.form)
        assertTrue(m.holdLeave())
        assertTrue(m.answerDiscard(true))
        assertEquals(ProfileForm(), m.state.value.form)
        // A save that answers after the screen closed: a failure is posted, the call not repeated.
        m.type(ProfileInput.NAME, "Again")
        gate = CompletableDeferred()
        answer = { throw FfiException.Refused(Refusal.NOT_ALLOWED) }
        m.save()
        waitUntil("the call") { calls.size == 1 }
        m.close()
        gate!!.complete(Unit)
        waitUntil("posted") { posted.size == 1 }
        assertEquals("mobile.profile.failed_why", posted.single().key)
        // Ok after leaving: nothing posted.
        gate = null
        answer = {}
        opened(m)
        m.type(ProfileInput.NAME, "Third")
        gate = CompletableDeferred()
        m.save()
        waitUntil("the second call") { calls.size == 2 }
        m.close()
        gate!!.complete(Unit)
        answered(m, 2)
        assertEquals(1, posted.size)
        assertEquals(2, calls.size)
    }

    @Test
    fun aSavesAnswerDropsAReadAskedBeforeIt() = runBlocking<Unit> {
        val m = model()
        opened(m)
        m.type(ProfileInput.NICKNAME, "bob")
        gate = CompletableDeferred()
        m.save()
        waitUntil("the save") { calls.size == 1 }
        // A read asked while the save runs answers the profile as it was before.
        readAnswer = ownProfile()
        readGate = CompletableDeferred()
        val before = reads.get()
        m.stateChanged()
        waitUntil("the read asked") { reads.get() > before }
        val done = readsDone.get()
        gate!!.complete(Unit)
        answered(m, 1)
        assertEquals("bob", m.state.value.profile!!.nickname.value)
        readGate!!.complete(Unit)
        // Ended: cancelled by the save's answer, or answered with the old profile.
        waitUntil("the read ended") { readsDone.get() > done }
        // A window in which the old profile must not come back.
        val until = System.nanoTime() + 300_000_000
        while (System.nanoTime() < until) {
            assertEquals("bob", m.state.value.profile!!.nickname.value)
            Thread.sleep(10)
        }
    }

    @Test
    fun aPickThatCannotBeTakenIsSaidAndNothingIsSent() = runBlocking<Unit> {
        // Before the profile is read (after a process death the picker's answer can come first).
        readGate = CompletableDeferred()
        val m = model()
        m.open()
        waitUntil("the read asked") { reads.get() == 1 }
        m.pickAvatar(Picked(byteArrayOf(1, 2)))
        assertEquals("mobile.profile.pick_again", m.state.value.said!!.text.key)
        assertNull(m.state.value.busy)
        readGate!!.complete(Unit)
        readGate = null
        m.state.await("read") { it.profile != null }
        // Sending stopped while the picker was open.
        current = ownProfile(canSend = false)
        m.stateChanged()
        m.state.await("cannot send") { it.profile?.canSend == false }
        m.pickAvatar(Picked(byteArrayOf(1, 2)))
        assertEquals("mobile.invite.not_connected", m.state.value.said!!.text.key)
        // The screen closed meanwhile: said as a notice.
        m.close()
        m.pickAvatar(Picked(byteArrayOf(1, 2)))
        assertEquals("mobile.profile.avatar_failed_why", posted.single().key)
        assertTrue(calls.isEmpty())
        assertTrue(copies().isEmpty())
    }

    @Test
    fun writesWaitForTheConnectionAndWhatWasTypedStays() = runBlocking<Unit> {
        val m = model()
        opened(m)
        m.connected(false)
        assertTrue(ProfileRules.notConnected(m.state.value))
        assertFalse(m.takesATap())
        m.type(ProfileInput.NICKNAME, "bobby")
        assertEquals("bobby", m.state.value.form.nickname)
        m.save()
        m.resetAvatar()
        m.pickAvatar(Picked(ByteArray(10)))
        assertNull(m.state.value.busy)
        assertEquals("mobile.invite.not_connected", m.state.value.said?.text?.key)
        assertTrue("sent", calls.isEmpty())
        m.connected(true)
        assertFalse(ProfileRules.notConnected(m.state.value))
        assertEquals("bobby", m.state.value.form.nickname)
        m.save()
        waitUntil("saved") { answered.get() == 1 }
        assertEquals(1, calls.size)
    }

    @Test
    fun aLaterReadClearsTheLineOfAnUnknownOutcome() = runBlocking<Unit> {
        val m = model()
        opened(m)
        m.type(ProfileInput.NICKNAME, "bobby")
        answer = { throw FfiException.Timeout() }
        m.save()
        val s = m.state.await("answered") { it.busy == null && it.said != null }
        assertEquals(true, s.said?.unsure)
        m.stateChanged()
        m.state.await("line gone") { it.said == null }
    }

    @Test
    fun aBurstOfKeystrokesReachesTheModelWholeAndInOrder() = runBlocking<Unit> {
        val m = model()
        opened(m)
        val text = "A walker B8yu " + "x".repeat(100)
        for (i in 1..text.length) {
            m.type(ProfileInput.BIO, text.substring(0, i))
            assertEquals(i, m.state.value.form.bio?.length)
        }
        assertEquals(text, m.state.value.form.bio)
    }
}
