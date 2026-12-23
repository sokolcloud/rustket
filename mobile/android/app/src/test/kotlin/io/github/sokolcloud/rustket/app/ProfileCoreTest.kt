package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.HostLibrary
import io.github.sokolcloud.rustket.RestStub
import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.Account
import io.github.sokolcloud.rustket.ffi.AccountSnapshot
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.FileToSend
import io.github.sokolcloud.rustket.ffi.OwnProfile
import io.github.sokolcloud.rustket.ffi.ProfileCheck
import io.github.sokolcloud.rustket.ffi.ProfileEdits
import io.github.sokolcloud.rustket.ffi.Rustket
import io.github.sokolcloud.rustket.waitUntil
import java.io.ByteArrayInputStream
import java.io.File
import java.io.InputStream
import java.nio.file.Files
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

/**
 * Gives [entry] a state the facade never sent. The entry takes the facade's states no more:
 * one still on its way (the first one, on a slow machine) would replace it.
 */
internal suspend fun setState(entry: AccountEntry, change: (AccountSnapshot) -> AccountSnapshot) {
    entry.watcher.cancelAndJoin()
    val t = entry.timedFlow.value
    entry.timedFlow.value = TimedSnapshot(change(t.snapshot), t.receivedAtMs)
}

/** A new revision of [entry]'s state, as the facade sends when the account's state changes ([setState]). */
internal suspend fun bumpRevision(entry: AccountEntry) = setState(entry) { it.copy(revision = it.revision + 1000u) }

/**
 * [AppCore]'s wiring of the profile screen over a real `Rustket` (the facade's profile calls
 * answered by a fake): the picked picture copied under `outgoing/avatar-*` never past
 * `max_bytes` and deleted after each answer, the start's sweep of an earlier process's avatar
 * copies (not this process's, not the composer's), the profile read again when the account's
 * state changes, and the model closed with its screen.
 */
class ProfileCoreTest {
    private val stubs = CopyOnWriteArrayList<RestStub>()
    private val rustkets = CopyOnWriteArrayList<Rustket>()
    private val outgoing: File = Files.createTempDirectory("profile-core").toFile().resolve("outgoing")
    private val logs = CopyOnWriteArrayList<String>()
    private val reads = AtomicInteger()
    private val answered = AtomicInteger()
    private val sent = CopyOnWriteArrayList<String>()
    @Volatile private var current: OwnProfile = ownProfile()
    @Volatile private var answer: () -> Unit = {}

    private val calls = object : ProfileCalls {
        override suspend fun profile(): OwnProfile {
            reads.incrementAndGet()
            return current
        }

        override fun check(edits: ProfileEdits) = ProfileCheck(null, null, null, edits.name != null || edits.nickname != null || edits.bio != null)

        override suspend fun save(edits: ProfileEdits): OwnProfile = current

        override suspend fun setAvatar(file: FileToSend) {
            try {
                // The copy the call gets: under the outgoing directory, in an avatar directory, there.
                val f = File(file.path)
                val dir = f.parentFile!!
                if (dir.parentFile == outgoing && dir.name.startsWith(Staging.AVATAR_PREFIX) && f.isFile) sent += dir.path
                answer()
            } finally {
                answered.incrementAndGet()
            }
        }

        override suspend fun resetAvatar() = Unit
    }

    private class Picked(val bytes: ByteArray) : PickedItem {
        override fun describe() = PickedMeta("me.png", "image/png", null)

        override fun open(): InputStream = ByteArrayInputStream(bytes)
    }

    @Before
    fun assume() {
        HostLibrary.assume()
        HostLibrary.assumeNoProxyFor127()
    }

    @After
    fun stop() {
        try {
            rustkets.forEach { it.close() }
        } finally {
            stubs.forEach { it.close() }
            outgoing.parentFile?.deleteRecursively()
        }
    }

    private fun core(): AppCore {
        val r = Rustket.withMemorySecrets(HostLibrary.tempDirs()).also { rustkets += it }
        return AppCore(
            r,
            debug = false,
            clock = { System.nanoTime() / 1_000_000 },
            log = { logs += it },
            outgoingDir = outgoing,
            profileCalls = { _: Account -> calls },
            // The stub's account never signs in.
            connected = { true },
        )
    }

    /** A started core with one account and its profile screen open. */
    private suspend fun profileOpen(core: AppCore = core()): Pair<AppCore, AccountEntry> {
        val s = RestStub().also { stubs += it }
        core.launch()
        // As an activity's start: the core starts suspended (a process may be started for a push).
        core.toForeground()
        core.lifecycle.state.await("started") { it == StartState.Started }
        core.probe(s.url).use { core.addServer(it) }
        val entry = core.accounts.value.single()
        core.openAccountScreen(entry.serverId)
        core.openProfile(entry.serverId)
        core.showProfile(entry.serverId)
        entry.profile.state.await("profile read") { it.open && it.profile != null }
        return core to entry
    }

    private fun children(): List<File> = outgoing.listFiles().orEmpty().toList()

    @Test
    fun aPictureOverTheLimitIsRefusedBeforeAnyCallAndNothingStays() = runBlocking<Unit> {
        current = ownProfile(maxBytes = 10u)
        val (core, entry) = profileOpen()
        core.pickAvatar(entry.serverId, Picked(ByteArray(11)))
        val s = entry.profile.state.await("refused") { it.busy == null && it.said != null }
        assertEquals("account.avatar_too_large", s.said!!.text.key)
        assertEquals(0, answered.get())
        assertTrue(children().isEmpty())
    }

    @Test
    fun aPictureWithinTheLimitIsSentFromItsCopyWhichGoesAfterEachAnswer() = runBlocking<Unit> {
        current = ownProfile(maxBytes = 10u)
        val (core, entry) = profileOpen()
        val answers = listOf<() -> Unit>({}, { throw FfiException.Network("down") })
        answers.forEachIndexed { i, a ->
            answer = a
            core.pickAvatar(entry.serverId, Picked(ByteArray(10)))
            waitUntil("answer ${i + 1}") { answered.get() == i + 1 }
            entry.profile.state.await("idle") { it.busy == null }
            assertEquals(i + 1, sent.size)
            waitUntil("copy ${i + 1} deleted") { !File(sent[i]).exists() }
        }
        waitUntil("outgoing empty") { children().isEmpty() }
    }

    @Test
    fun theStartSweepsAnEarlierProcesssAvatarCopiesOnly() = runBlocking<Unit> {
        outgoing.mkdirs()
        val past = System.currentTimeMillis() - 60_000
        fun dir(name: String, at: Long) = File(outgoing, name).also { d ->
            d.mkdirs()
            File(d, "f.png").apply { writeText("x") }.setLastModified(at)
            d.setLastModified(at)
        }
        val earlier = dir(Staging.AVATAR_PREFIX + "old", past)
        // The composer's copy of a minute ago: kept for a day, as before.
        val upload = dir("upload", past)
        val core = core()
        // A copy of this process (a call still needs it): newer than the core.
        val mine = dir(Staging.AVATAR_PREFIX + "mine", System.currentTimeMillis() + 5_000)
        core.launch()
        // As an activity's start: the core starts suspended (a process may be started for a push).
        core.toForeground()
        core.lifecycle.state.await("started") { it == StartState.Started }
        waitUntil("the sweep") { logs.any { it.startsWith("outgoing: ") } }
        assertFalse(earlier.exists())
        assertTrue(upload.exists())
        assertTrue(mine.exists())
    }

    @Test
    fun theProfileIsReadAgainWhenTheAccountsStateChanges() = runBlocking<Unit> {
        val (_, entry) = profileOpen()
        val before = reads.get()
        current = ownProfile(name = "Changed")
        bumpRevision(entry)
        waitUntil("read again") { reads.get() > before }
        entry.profile.state.await("new profile") { it.profile?.name?.value == "Changed" }
    }

    @Test
    fun leavingTheProfileClosesItsModel() = runBlocking<Unit> {
        val (core, entry) = profileOpen()
        entry.profile.type(ProfileInput.NAME, "Typed")
        assertEquals(ProfileForm(name = "Typed"), entry.profile.state.value.form)
        core.back(Screen.Profile(entry.serverId))
        val s = entry.profile.state.await("closed") { !it.open }
        assertEquals(ProfileForm(), s.form)
        // Closed: a state change reads nothing.
        val before = reads.get()
        bumpRevision(entry)
        val until = System.nanoTime() + 300_000_000
        while (System.nanoTime() < until) {
            assertEquals(before, reads.get())
            Thread.sleep(10)
        }
    }
}
