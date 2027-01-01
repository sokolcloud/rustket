package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.HostLibrary
import io.github.sokolcloud.rustket.RestStub
import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.Account
import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.Connection
import io.github.sokolcloud.rustket.ffi.HostDirs
import io.github.sokolcloud.rustket.ffi.NameCheck
import io.github.sokolcloud.rustket.ffi.NewRoom
import io.github.sokolcloud.rustket.ffi.PushNote
import io.github.sokolcloud.rustket.ffi.PushNoteKind
import io.github.sokolcloud.rustket.ffi.PushState
import io.github.sokolcloud.rustket.ffi.PushStatus
import io.github.sokolcloud.rustket.ffi.RoomListSnapshot
import io.github.sokolcloud.rustket.ffi.RoomObserver
import io.github.sokolcloud.rustket.ffi.Rustket
import io.github.sokolcloud.rustket.ffi.SecretsBackend
import io.github.sokolcloud.rustket.ffi.SyncStatus
import io.github.sokolcloud.rustket.waitUntil
import java.io.File
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.CountDownLatch
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

/** An id as the core draws it: 17 letters and digits. */
private val ACCOUNT_ID = Regex("[0-9A-Za-z]{17}")

/**
 * [AppCore]'s wiring of push over a real `Rustket` (the facade's push and lifecycle calls
 * recorded, Android's side faked): the core starts suspended and only an activity's start
 * resumes it; a push is shown without the start and by the rules, one that cannot be read yet waits for it (all of them to one deadline); the token follows
 * the start, the switch and the foreground; a tap only navigates; the cancels; the settings'
 * section. Nothing of a push or of the token reaches the log.
 */
class PushCoreTest {
    private companion object {
        /** The wall clock of [core]. */
        const val WALL = 1_700_000_000_000L
    }

    private val stubs = CopyOnWriteArrayList<RestStub>()
    private val rustkets = CopyOnWriteArrayList<Rustket>()
    private val logs = CopyOnWriteArrayList<String>()
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val platform = FakePush()
    private val calls = FakePushCalls()

    /** The facade's lifecycle calls in order; `start` waits for [startGate]. */
    private val life = CopyOnWriteArrayList<String>()
    @Volatile private var gate = CompletableDeferred<Unit>().apply { complete(Unit) }

    @Before
    fun assume() {
        HostLibrary.assume()
        HostLibrary.assumeNoProxyFor127()
    }

    @After
    fun stop() {
        try {
            scope.cancel()
            rustkets.forEach { it.close() }
        } finally {
            stubs.forEach { it.close() }
        }
        for (l in logs) {
            // An account's id is random and may itself hold "r1" or "Bob".
            val said = l.replace(ACCOUNT_ID, "")
            assertFalse(l, l.contains(MARKER_TEXT) || l.contains(MARKER_TOKEN) || said.contains("r1") || said.contains("Bob"))
        }
        assertPushLogsPlain(logs)
    }

    /** The next starts of the core throw. */
    @Volatile private var startFails = false

    private fun core(
        waitMs: Long = AppCore.PUSH_START_WAIT_MS,
        roomWaitMs: Long = 300,
        seenMs: Long = 20,
        dirs: HostDirs = HostLibrary.tempDirs(),
        clock: () -> Long = { System.nanoTime() / 1_000_000 },
        pushes: (Rustket) -> PushCalls = { calls },
    ): AppCore {
        val r = Rustket.withMemorySecrets(dirs).also { rustkets += it }
        val real = LifeCalls.of(r)
        val recorded = object : LifeCalls {
            override fun beginSuspended() {
                life += "beginSuspended"
                real.beginSuspended()
            }

            override suspend fun start() {
                life += "start"
                gate.await()
                if (startFails) throw java.io.IOException("the start failed")
                real.start()
            }

            override suspend fun suspend() {
                life += "suspend"
                real.suspend()
            }

            override fun resume() {
                life += "resume"
                real.resume()
            }

            override suspend fun secretsStatus(): SecretsBackend {
                life += "secrets"
                return real.secretsStatus()
            }
        }
        return AppCore(
            r,
            debug = false,
            clock = clock,
            wallClock = { WALL },
            log = { logs += it },
            push = platform,
            pushCalls = pushes(r),
            lifeCalls = recorded,
            pushStartWaitMs = waitMs,
            pushRoomWaitMs = roomWaitMs,
            seenMs = seenMs,
            startCalls = opens,
        )
    }

    /** The rooms opened, the last one last. */
    private val rooms = CopyOnWriteArrayList<FakeRoom>()

    /** Rooms and threads on fake handles, with the server's rows. */
    private val opens = object : StartCalls {
        override suspend fun openTarget(account: Account, target: AppTarget, observer: RoomObserver): RoomHandle =
            FakeRoom().also {
                it.roomId = (target as AppTarget.Room).rid
                it.observer = observer
                rooms += it
                it.publish(timeline())
            }

        override suspend fun openThread(account: Account, rid: String, tmid: String, observer: RoomObserver): RoomHandle =
            FakeRoom().also {
                it.roomId = rid
                it.observer = observer
                it.publish(timeline())
            }

        override suspend fun createRoom(account: Account, room: NewRoom): String = throw AssertionError("no create")

        override suspend fun checkRoomName(account: Account, name: String): NameCheck = throw AssertionError("no check")
    }

    /** Room [rid] opened, not on screen yet: the test says when it is ([RoomSession.screen]). */
    private suspend fun openRoom(core: AppCore, sid: String, rid: String): RoomSession {
        core.openTarget(sid, AppTarget.Room(rid), rid)
        return core.session.await("the room") { it?.key == OpenRoom(sid, rid) }!!.also { s -> s.phase.await("open") { it == RoomPhase.Open } }
    }

    private suspend fun openThread(core: AppCore, room: RoomSession, tmid: String): RoomSession {
        core.openThread(room.key, tmid)
        return shownThread(core, tmid)
    }

    private suspend fun shownThread(core: AppCore, tmid: String): RoomSession =
        core.threadSession.await("the thread") { it?.thread?.tmid == tmid }!!.also { s -> s.phase.await("open") { it == RoomPhase.Open } }

    /** What was cancelled of rooms and threads. */
    private fun gone(): List<String> = platform.shelf.cancelled.filter { "|" in it }

    /** A started core with one (never signed-in) account; its id. */
    private suspend fun withAccount(core: AppCore): String {
        val s = RestStub().also { stubs += it }
        core.launch()
        core.lifecycle.state.await("started") { it == StartState.Started }
        core.probe(s.url).use { core.addServer(it) }
        return core.accounts.value.single().serverId
    }

    @Test
    fun theCoreStartsSuspendedAndAnActivityResumesIt() = runBlocking<Unit> {
        val core = core()
        core.launch()
        core.lifecycle.state.await("started") { it == StartState.Started }
        waitUntil("the start's secrets") { life.contains("secrets") }
        assertEquals(listOf("beginSuspended", "start", "secrets"), life.toList())
        // Nothing resumes until an activity starts (a push may come meanwhile).
        core.pushArrived(mapOf("title" to "x"))
        assertFalse(life.contains("resume"))
        core.toForeground()
        waitUntil("resumed") { life.size == 5 }
        assertEquals(listOf("beginSuspended", "start", "secrets", "resume", "secrets"), life.toList())
        core.toBackground()
        waitUntil("suspended") { life.size == 6 }
        assertEquals("suspend", life.last())
    }

    @Test
    fun aPushIsShownByTheRules() = runBlocking<Unit> {
        val core = core()
        val sid = withAccount(core)
        calls.answer = { data -> if (data["kind"] == "plain") note(kind = PushNoteKind.PLAIN, account = null, room = null) else note(account = sid) }
        // In the background: one notification for the room.
        core.pushArrived(mapOf("kind" to "message"))
        assertEquals(1, platform.shown.size)
        assertEquals("$sid|r1", platform.shown.single().tag)
        assertEquals(PushTarget(sid, "r1", null), platform.shown.single().target)
        // In the foreground: room messages are not shown, a plain note is.
        core.toForeground()
        core.pushArrived(mapOf("kind" to "message"))
        assertEquals(1, platform.shown.size)
        core.pushArrived(mapOf("kind" to "plain"))
        assertEquals(2, platform.shown.size)
        // Notifications off: nothing.
        core.toBackground()
        core.setNotifications(false)
        core.appSettings.await("off") { !it.notifications }
        core.pushArrived(mapOf("kind" to "plain"))
        core.pushArrived(mapOf("kind" to "message"))
        assertEquals(2, platform.shown.size)
        // Not read by the facade: nothing.
        core.setNotifications(true)
        calls.answer = { null }
        core.pushArrived(mapOf("kind" to "message"))
        assertEquals(2, platform.shown.size)
        assertTrue(logs.any { it.startsWith("push 1 shown (MESSAGE)") })
    }

    @Test
    fun aPushThatCannotBeReadYetIsReadAgainAfterTheStart() = runBlocking<Unit> {
        // Without the start: the facade throws, or it knows no account.
        for (throws in listOf(true, false)) {
            life.clear()
            platform.shown.clear()
            gate = CompletableDeferred()
            val core = core(waitMs = 600_000)
            val reads = AtomicInteger()
            calls.anAccount = throws
            calls.answer = {
                reads.incrementAndGet()
                when {
                    gate.isCompleted -> note()
                    throws -> throw IllegalStateException()
                    else -> null
                }
            }
            core.launch()
            val arriving = scope.async { core.pushArrived(emptyMap()) }
            waitUntil("read before the start") { reads.get() == 1 && life.contains("start") }
            assertTrue(platform.shown.isEmpty())
            gate.complete(Unit)
            withTimeout(30_000) { arriving.await() }
            assertEquals("acc|r1", platform.shown.single().tag)
            assertEquals(2, reads.get())
        }
    }

    /** Directories as an earlier process left them: the terms accepted, one account of user `u1`. */
    private fun savedAccount(config: String = "", acceptTerms: Boolean = true): HostDirs = HostLibrary.tempDirs(acceptTerms).also { dirs ->
        File(dirs.configDir, "config.toml").appendText(
            config + "[[servers]]\nid = \"s1\"\nurl = \"https://chat.example.com\"\ndisplay_name = \"Work\"\nuser_id = \"u1\"\n",
        )
    }

    /** A message of room `r1` as the gateway sends it, for [user]. */
    private fun message(id: String, user: String = "u1") = mapOf(
        "ejson" to """{"host":"https://chat.example.com/","rid":"r1","type":"c","messageId":"$id"}""",
        "title" to "Bob",
        "message" to MARKER_TEXT,
        "userId" to user,
    )

    /** The facade itself reads the push here: at once, from the config file, while the start hangs. */
    @Test
    fun aPushIsShownWithoutTheStart() = runBlocking<Unit> {
        gate = CompletableDeferred()
        val core = core(waitMs = 600_000, dirs = savedAccount(), pushes = { PushCalls.of(it, "") })
        core.launch()
        withTimeout(30_000) { core.pushArrived(message("m1"), sentMs = WALL - 60_000) }
        val shown = platform.shown.single()
        assertEquals("s1|r1", shown.tag)
        assertEquals(PushTarget("s1", "r1", null), shown.target)
        assertEquals(WALL - 60_000, shown.at)
        assertEquals("m1", shown.lineId)
        // Another user's: nothing, and no notice either.
        withTimeout(30_000) { core.pushArrived(message("m2", user = "u2")) }
        assertEquals(1, platform.shown.size)
        // Nor does the notice about dropped ones wait.
        withTimeout(30_000) { core.pushesDropped() }
        assertEquals(PushNotice.MISSED.tag, platform.shown.last().tag)
        assertEquals(StartState.Starting, core.lifecycle.state.value)
        assertTrue(logs.any { it == "push 1 shown (MESSAGE)" })
        assertTrue(logs.any { it == "push 2 not shown (null)" })
        gate.complete(Unit)
    }

    /** One more signed-in account of a config file, on the server [host]. */
    private fun another(id: String, host: String, name: String, user: String?) =
        "[[servers]]\nid = \"$id\"\nurl = \"https://$host\"\ndisplay_name = \"$name\"\n" + (user?.let { "user_id = \"$it\"\n" } ?: "")

    /** Answered by the facade itself, from the config file, while the start hangs. */
    @Test
    fun withTwoAccountsAPushNamesItsWorkspaceWithoutTheStart() = runBlocking<Unit> {
        gate = CompletableDeferred()
        val table = listOf(
            // (the other servers, the title)
            "" to "Bob",
            another("s2", "two.example.com", "Home", user = "u2") to "Work · Bob",
            // Nobody is signed in there: no push comes from it.
            another("s2", "two.example.com", "Home", user = null) to "Bob",
            // One name twice: the address tells them apart.
            another("s2", "two.example.com", "Work", user = "u2") to "chat.example.com · Bob",
        )
        for ((i, row) in table.withIndex()) {
            platform.shown.clear()
            val (others, title) = row
            val core = core(waitMs = 600_000, dirs = savedAccount(others), pushes = { PushCalls.of(it, "") })
            core.launch()
            withTimeout(30_000) { core.pushArrived(message("m1")) }
            assertEquals("$i", title, (platform.shown.single().title as PushText.Plain).text)
            assertEquals(StartState.Starting, core.lifecycle.state.value)
        }
        gate.complete(Unit)
    }

    @Test
    fun theNumberOfAccountsIsAskedForEachPush() = runBlocking<Unit> {
        val core = core()
        val sid = withAccount(core)
        calls.answer = { note(account = sid) }
        // null: the facade fails to say.
        for (many in listOf(false, true, false, null)) {
            calls.manyAccounts = many
            core.pushArrived(emptyMap())
            assertEquals("$many", if (many == false) "Bob" else "Work chat · Bob", (platform.shown.last().title as PushText.Plain).text)
        }
        assertEquals(4, platform.shown.size)
    }

    @Test
    fun waitingPushesShareOneWait() = runBlocking<Unit> {
        gate = CompletableDeferred()
        val now = AtomicLong(1_000)
        val core = core(waitMs = 60_000, clock = now::get)
        calls.answer = { throw IllegalStateException() }
        core.launch()
        // The process is 59.9 s old: the first waits what is left, the others not at all.
        now.addAndGet(59_900)
        withTimeout(30_000) { core.pushArrived(emptyMap()) }
        now.addAndGet(100)
        withTimeout(30_000) { repeat(2) { core.pushArrived(emptyMap()) } }
        assertEquals(3, platform.shown.size)
        assertEquals(StartState.Starting, core.lifecycle.state.value)
        gate.complete(Unit)
    }

    @Test
    fun aFailedStartIsNotWaitedFor() = runBlocking<Unit> {
        startFails = true
        val core = core(waitMs = 600_000)
        calls.answer = { throw IllegalStateException() }
        core.launch()
        withTimeout(30_000) { core.pushArrived(emptyMap()) }
        assertEquals(PushNotice.UNREAD.tag, platform.shown.single().tag)
        // No time given: now.
        assertEquals(WALL, platform.shown.single().at)
        assertTrue(core.lifecycle.state.value is StartState.Failed)
    }

    @Test
    fun aSwitchedOffPhoneShowsNothingWithoutTheStart() = runBlocking<Unit> {
        startFails = true
        val core = core(dirs = savedAccount("[ui]\ndesktop_notifications = false\n"), pushes = { PushCalls.of(it, "") })
        core.launch()
        core.pushArrived(message("m1"))
        core.pushesDropped()
        assertTrue(platform.shown.isEmpty())
        assertTrue(logs.any { it == "push 1 not shown (MESSAGE)" })
        assertTrue(logs.any { it == "push notice MISSED not shown" })
    }

    @Test
    fun aPushThatCannotBeReadBecomesANotice() = runBlocking<Unit> {
        val core = core()
        withAccount(core)
        calls.answer = { throw IllegalStateException(MARKER_TEXT) }
        core.pushArrived(emptyMap(), sentMs = WALL - 5)
        val shown = platform.shown.single()
        assertEquals(PushNotice.UNREAD.tag, shown.tag)
        assertEquals("desktop.hidden_body", (shown.line as PushText.Localized).text.key)
        assertEquals(WALL - 5, shown.at)
        assertTrue(logs.any { it == "push 1: IllegalStateException" })
        // The app comes to the foreground: the notice goes, and none is shown there.
        core.toForeground()
        assertTrue(platform.shelf.tags.isEmpty())
        core.pushArrived(emptyMap())
        assertEquals(1, platform.shown.size)
        core.toBackground()
        core.setNotifications(false)
        core.pushArrived(emptyMap())
        assertEquals(1, platform.shown.size)
    }

    @Test
    fun droppedPushesAreSaidOnceSomebodyIsSignedIn() = runBlocking<Unit> {
        val core = core()
        withAccount(core)
        // Nobody is signed in: nothing was missed.
        calls.anAccount = false
        core.pushesDropped()
        assertTrue(platform.shown.isEmpty())
        calls.anAccount = true
        core.pushesDropped()
        val shown = platform.shown.single()
        assertEquals(PushNotice.MISSED.tag, shown.tag)
        assertEquals("mobile.push.missed", (shown.line as PushText.Localized).text.key)
        core.toForeground()
        assertTrue(platform.shelf.tags.isEmpty())
        core.pushesDropped()
        assertEquals(1, platform.shown.size)
    }

    /** Neither notice on a phone where nobody is signed in, whatever the start came to; asked of the facade itself. */
    @Test
    fun noNoticeWithoutAnAccount() = runBlocking<Unit> {
        fun throwing(r: Rustket) = object : PushCalls by PushCalls.of(r, "") {
            override fun note(data: Map<String, String>): PushNote? = throw IllegalStateException()
        }
        for (fails in listOf(true, false)) {
            startFails = fails
            val core = core(pushes = ::throwing)
            // Its account, where it has one, was never signed in.
            if (fails) core.launch() else withAccount(core)
            core.pushArrived(emptyMap())
            core.pushesDropped()
            assertTrue("$fails", platform.shown.isEmpty())
        }
        // The terms are not what held them back.
        startFails = true
        val core = core(dirs = savedAccount(), pushes = ::throwing)
        core.launch()
        core.pushArrived(emptyMap())
        core.pushesDropped()
        assertEquals(PushNotice.entries.map { it.tag }, platform.shown.map { it.tag })
    }

    /** With the core not started too: the terms are read from the config file. */
    @Test
    fun noNoticeWhileTheTermsArePending() = runBlocking<Unit> {
        startFails = true
        val core = core(dirs = savedAccount(acceptTerms = false))
        core.launch()
        assertTrue(core.terms.value.pending)
        calls.answer = { throw IllegalStateException() }
        core.pushArrived(emptyMap())
        core.pushesDropped()
        assertTrue(platform.shown.isEmpty())
        // Accepted before: the notice comes without the start.
        val other = core(dirs = savedAccount())
        other.launch()
        other.pushesDropped()
        assertEquals(PushNotice.MISSED.tag, platform.shown.single().tag)
    }

    @Test
    fun theTokenFollowsTheSignInTheSwitchAndTheForeground() = runBlocking<Unit> {
        platform.prefs.held = false
        val core = core()
        signedIn(core)
        waitUntil("the token given after the sign-in") { calls.given.size == 1 }
        assertEquals(MARKER_TOKEN, calls.given.single())
        core.toBackground()
        core.toForeground()
        waitUntil("given again in the foreground") { calls.given.size == 2 }
        core.setNotifications(false)
        waitUntil("deleted at Firebase") { platform.fakeMessaging.deletes.get() == 1 }
        assertEquals(1, calls.clears.get())
        core.setNotifications(true)
        waitUntil("given again") { calls.given.size == 3 }
        platform.fakeMessaging.token = "$MARKER_TOKEN-new"
        core.pushTokenRenewed()
        waitUntil("the new one given") { calls.given.size == 4 }
        assertEquals("$MARKER_TOKEN-new", calls.given.last())
        // The system blocks notifications: the next check clears.
        platform.allowedNow = false
        core.refreshPush()
        waitUntil("cleared") { calls.clears.get() == 2 }
        assertFalse(core.pushSection.first().blocked == null)
    }

    @Test
    fun aDeviceWithoutPlayServicesIsAskedForNoToken() = runBlocking<Unit> {
        platform.prefs.held = false
        platform.deliversNow = false
        val core = core()
        signedIn(core)
        waitUntil("the sign-in handled") { platform.deliversReads.get() > 0 }
        val before = platform.deliversReads.get()
        core.toBackground()
        core.toForeground()
        waitUntil("the check handled") { platform.deliversReads.get() > before }
        assertEquals(emptyList<String>(), platform.fakeMessaging.order.toList())
        assertEquals(false, platform.prefs.held)
        platform.deliversNow = true
        core.toBackground()
        core.toForeground()
        waitUntil("the token given") { calls.given.isNotEmpty() }
    }

    @Test
    fun aSwitchOffIsMarkedBeforeTheSettingIsSaved() = runBlocking<Unit> {
        val core = core()
        signedIn(core)
        waitUntil("the token given") { calls.given.isNotEmpty() }
        core.appSettings.await("on") { it.notifications }
        // The switch's value at each write of the mark.
        val marks = CopyOnWriteArrayList<Boolean>()
        platform.prefs.onSetPending = { on -> if (on) marks += core.appSettings.value.notifications }
        core.setNotifications(false)
        // Marked while the setting still said on (the token flow's own mark comes after it). Not
        // the stored mark itself: the flow's clear may already have removed it.
        assertEquals(true, marks.firstOrNull())
        // Already off: no new mark from the switch (a window in which nothing may happen).
        waitUntil("the flow's clear done") { !platform.prefs.pending }
        val before = marks.size
        core.setNotifications(false)
        Thread.sleep(300)
        assertEquals(before, marks.size)
    }

    @Test
    fun aBuildWithoutFirebaseMarksNothing() = runBlocking<Unit> {
        val unconfigured = FakePush(configured = false)
        val r = Rustket.withMemorySecrets(HostLibrary.tempDirs()).also { rustkets += it }
        val core = AppCore(r, debug = false, clock = { System.nanoTime() / 1_000_000 }, log = { logs += it }, push = unconfigured, pushCalls = calls)
        core.launch()
        core.lifecycle.state.await("started") { it == StartState.Started }
        core.appSettings.await("on") { it.notifications }
        core.setNotifications(false)
        core.appSettings.await("off") { !it.notifications }
        Thread.sleep(300)
        assertFalse(unconfigured.prefs.pending)
        assertEquals(0, unconfigured.fakeMessaging.deleteTries.get())
    }

    @Test
    fun turningTheSwitchOnAsksForThePermission() = runBlocking<Unit> {
        platform.mayAskNow = true
        val core = core()
        core.launch()
        val asked = scope.async { core.permissionAsks.first() }
        core.setNotifications(false)
        core.setNotifications(true)
        withTimeout(10_000) { asked.await() }
        // Spent only when an activity shows the dialog (a process without one keeps the ask).
        assertFalse(platform.asked)
        core.permissionLaunched()
        assertTrue(platform.asked)
    }

    /** A started core, in the foreground, with one account signed in on the stub (no session: its WebSocket answers 404). */
    private suspend fun signedIn(core: AppCore): Pair<String, RestStub> {
        val s = signInStub().also { stubs += it }
        core.launch()
        core.toForeground()
        core.lifecycle.state.await("started") { it == StartState.Started }
        return signInOn(core, s) to s
    }

    /** A process started without an activity, over [dirs] and [store] as an earlier process left them. */
    private fun restarted(dirs: HostDirs, store: MapStore): AppCore {
        val r = Rustket.withHostSecrets(dirs, store).also { rustkets += it }
        return AppCore(r, debug = false, clock = { System.nanoTime() / 1_000_000 }, log = { logs += it }, push = platform, pushCalls = calls)
    }

    @Test
    fun aRestoredAccountKeepsItsToken() = runBlocking<Unit> {
        val s = signInStub().also { stubs += it }
        val dirs = HostLibrary.tempDirs()
        val store = MapStore()
        savedSignIn(s, dirs, store)
        platform.prefs.held = true
        // The next process, for a push: its account's stored token cannot be read yet.
        val gate = CountDownLatch(1)
        store.gate = gate
        try {
            val core = restarted(dirs, store)
            core.launch()
            core.lifecycle.state.await("started") { it == StartState.Started }
            val entry = core.accounts.value.single()
            assertEquals(AccountPhase.Restoring, entry.timed.value.snapshot.phase)
            // A push is shown meanwhile, and nothing of the token is touched (a window).
            calls.answer = { note(account = entry.serverId) }
            core.pushArrived(emptyMap())
            assertEquals(1, platform.shown.size)
            Thread.sleep(500)
            assertEquals(emptyList<String>(), platform.fakeMessaging.order.toList())
            assertEquals(0, calls.clears.get())
            gate.countDown()
            entry.timed.await("restored, suspended") { it.snapshot.phase == AccountPhase.Suspended }
            waitUntil("the token given") { calls.given.size == 1 }
        } finally {
            gate.countDown()
        }
        assertEquals(listOf("token"), platform.fakeMessaging.order.toList())
        assertEquals(0, calls.clears.get())
    }

    @Test
    fun theLastAccountToLeaveClearsTheToken() = runBlocking<Unit> {
        platform.prefs.held = false
        val core = core()
        val order = platform.fakeMessaging.order
        val (first, _) = signedIn(core)
        waitUntil("the token given") { calls.given.isNotEmpty() }
        assertEquals("nothing before the sign-in", 0, platform.fakeMessaging.deleteTries.get())
        val second = signInOn(core, signInStub().also { stubs += it })
        val asked = order.size
        // One signs out, the other stays: nothing changes (a window).
        core.logout(first)
        core.accounts.value.single { it.serverId == first }.timed.await("signed out") { it.snapshot.phase is AccountPhase.SignedOut }
        Thread.sleep(500)
        assertEquals(asked, order.size)
        assertEquals(0, calls.clears.get())
        // The last one signs out.
        core.logout(second)
        waitUntil("cleared") { logs.contains("push token cleared") }
        assertEquals(listOf("delete", "installation"), order.drop(asked))
        assertEquals(1, calls.clears.get())
    }

    /** A server that did not confirm a sign-out may go on sending to the token: it is replaced, and the account that stays registers the new one. */
    @Test
    fun aSignOutTheServerDidNotConfirmReplacesTheToken() = runBlocking<Unit> {
        platform.prefs.held = false
        val core = core()
        signedIn(core)
        val stub = signInStub().also { stubs += it }
        val second = signInOn(core, stub)
        waitUntil("the token given") { calls.given.isNotEmpty() }
        val (deletes, given) = platform.fakeMessaging.deletes.get() to calls.given.size
        stub.route("POST", "/api/v1/logout", RestStub.Reply.json(500, """{"success":false}"""))
        core.logout(second)
        waitUntil("a new one given") { platform.fakeMessaging.deletes.get() == deletes + 1 && calls.given.size > given }
        waitUntil("the mark gone") { !platform.prefs.renew }
        // A removal does not wait for the server.
        val third = signInOn(core, signInStub().also { stubs += it })
        core.removeServer(third)
        waitUntil("replaced again") { platform.fakeMessaging.deletes.get() == deletes + 2 }
        waitUntil("the mark gone again") { !platform.prefs.renew }
        assertEquals("nothing cleared: one is signed in", 0, calls.clears.get())
    }

    /** "Reply" is there only where the account would send it. */
    @Test
    fun aPushAsksTheAccountForItsReply() = runBlocking<Unit> {
        val core = core()
        val (sid, _) = signedIn(core)
        core.toBackground()
        calls.answer = { note(account = sid) }
        core.pushArrived(mapOf("x" to "y"))
        assertTrue(platform.shown.last().act!!.reply)
        platform.prefs.renew = true
        core.pushArrived(mapOf("x" to "y"))
        assertFalse(platform.shown.last().act!!.reply)
        platform.prefs.renew = false
        core.logout(sid)
        core.accounts.value.single().timed.await("signed out") { it.snapshot.phase is AccountPhase.SignedOut }
        core.pushArrived(mapOf("x" to "y"))
        assertFalse(platform.shown.last().act!!.reply)
    }

    @Test
    fun removingTheLastSignedInServerClearsTheToken() = runBlocking<Unit> {
        val core = core()
        val (sid, _) = signedIn(core)
        waitUntil("the token given") { calls.given.isNotEmpty() }
        val before = calls.clears.get()
        core.removeServer(sid)
        waitUntil("cleared") { calls.clears.get() == before + 1 }
        waitUntil("no longer held") { platform.prefs.held == false }
    }

    /** Also when the removal is all that says so: no state of the account tells of a sign-out first. */
    @Test
    fun aServerGoneWithoutASignOutStateClearsTheToken() = runBlocking<Unit> {
        platform.prefs.held = false
        val core = core()
        val sid = withAccount(core)
        core.toForeground()
        val entry = core.accounts.value.single()
        setState(entry) { it.copy(phase = AccountPhase.SignedIn) }
        core.pushTokenRenewed()
        waitUntil("the token given") { calls.given.isNotEmpty() }
        core.removeServer(sid)
        waitUntil("no longer held") { platform.prefs.held == false }
        assertEquals(1, calls.clears.get())
    }

    @Test
    fun aNewInstallationWithNobodySignedInNeverTouchesFirebase() = runBlocking<Unit> {
        platform.prefs.processStarted(ranBefore = false)
        val core = core()
        withAccount(core)
        core.toForeground()
        core.setNotifications(false)
        core.setNotifications(true)
        core.toBackground()
        core.toForeground()
        // A window in which nothing may happen.
        Thread.sleep(500)
        assertEquals(emptyList<String>(), platform.fakeMessaging.order.toList())
        assertEquals(0, calls.clears.get())
        assertTrue(calls.given.isEmpty())
    }

    @Test
    fun aSignInAsksOnceAndASignOutCancelsTheAccountsNotifications() = runBlocking<Unit> {
        platform.mayAskNow = true
        val core = core()
        val asks = java.util.concurrent.atomic.AtomicInteger()
        scope.launch { core.permissionAsks.collect { asks.incrementAndGet() } }
        val (sid, _) = signedIn(core)
        waitUntil("asked after the sign-in") { asks.get() == 1 }
        // The activity showed the dialog: spent.
        core.permissionLaunched()
        platform.shelf.tags += listOf("$sid|r1", "$sid|", "plain")
        core.logout(sid)
        waitUntil("the account's notifications cancelled") { "$sid|r1" in platform.shelf.cancelled && "$sid|" in platform.shelf.cancelled }
        assertTrue("plain" in platform.shelf.tags)
        // Signed in again: not asked again (a window in which nothing may happen).
        val entry = core.accounts.value.single()
        entry.timed.await("signed out") { it.snapshot.phase is AccountPhase.SignedOut }
        core.loginPassword(sid, "alice", "alicepass")
        entry.timed.await("signed in again") { it.snapshot.phase == AccountPhase.SignedIn }
        Thread.sleep(300)
        assertEquals(1, asks.get())
    }

    @Test
    fun aTappedRoomTheListLacksEndsOnTheListAndAsksTheServerNothing() = runBlocking<Unit> {
        val core = core()
        val (sid, s) = signedIn(core)
        val entry = core.accounts.value.single()
        // The account's list, loaded, without the room. The stub has no session, so the facade
        // never loads one: the test stands in for the load, also over a list the facade
        // publishes meanwhile.
        val loaded = RoomListView.EMPTY.copy(revision = 1u, loaded = true)
        scope.launch { entry.viewFlow.collect { if (!it.loaded) entry.viewFlow.value = loaded } }
        entry.viewFlow.await("the list loaded") { it.loaded }
        val before = s.requests.size
        core.openPush(PushTap.ACTION, sid, "tapped-room-id", "tapped-thread-id")
        core.messages.await("not in your list") { list -> list.any { it.text.key == "mobile.link.room_not_found" } }
        val nav = core.nav.value
        assertEquals(sid, nav.selected)
        assertNull(nav.room)
        assertNull(nav.opening)
        assertNull(core.roomRequest.value)
        // A window in which no request for the room may go out.
        Thread.sleep(300)
        val after = s.requests.drop(before)
        assertFalse(after.toString(), after.any { r -> listOf(r.path, r.query.orEmpty(), r.body).any { "tapped-" in it } })
    }

    /**
     * The first message of a new conversation: its room is not in the list of before the app
     * went away and comes with the next one. The tap waits for it instead of saying "not in
     * your list".
     */
    @Test
    fun aTappedRoomThatArrivesWithTheNextListOpens() = runBlocking<Unit> {
        val core = core(roomWaitMs = 20_000)
        val (sid, _) = signedIn(core)
        val entry = core.accounts.value.single()
        // The list of before: loaded, without the room (the test stands in for the facade's
        // list, as above), until the room is let in.
        val arrived = java.util.concurrent.atomic.AtomicBoolean(false)
        val before = RoomListView.EMPTY.copy(revision = 1u, loaded = true)
        val after = before.copy(revision = 2u, sections = listOf(section("s", row("new-room-id"))))
        scope.launch {
            entry.viewFlow.collect { v ->
                val want = if (arrived.get()) after else before
                if (v != want) entry.viewFlow.value = want
            }
        }
        entry.viewFlow.await("the list loaded") { it.loaded }
        core.openPush(PushTap.ACTION, sid, "new-room-id", null)
        core.roomRequest.await("the room asked") { it != null }
        // A window in which the tap must neither give up nor open anything.
        Thread.sleep(400)
        assertFalse(core.messages.value.any { it.text.key == "mobile.link.room_not_found" })
        assertNull(core.nav.value.room)
        arrived.set(true)
        entry.viewFlow.value = after
        // The facade knows no such room: the app leaves it again with a sentence, maybe before this looks.
        waitUntil("the room opened") {
            core.nav.value.room == OpenRoom(sid, "new-room-id") || core.messages.value.any { it.text.key == "mobile.room.closed_gone" }
        }
        core.roomRequest.await("the request taken") { it == null }
        assertFalse(core.messages.value.any { it.text.key == "mobile.link.room_not_found" })
    }

    @Test
    fun aTapIsCheckedAndOnlyNavigates() = runBlocking<Unit> {
        val core = core()
        val sid = withAccount(core)
        val nav = core.nav.value
        // Hostile or foreign extras: nothing.
        core.openPush("android.intent.action.VIEW", sid, "r1", null)
        core.openPush(PushTap.ACTION, "not-an-account", "r1", null)
        core.openPush(PushTap.ACTION, sid + "x", "r1", null)
        // A valid tap: the room asked of the account's list (never of the server).
        core.openPush(PushTap.ACTION, sid, "r1", "t1")
        val request = core.roomRequest.await("the room asked") { it != null }!!
        assertEquals(RoomRequest(sid, "r1", null, "t1", listOnly = true), request)
        assertEquals(nav.room, core.nav.value.room)
        // Without a room (or with a hostile one): the account's list.
        core.openPush(PushTap.ACTION, sid, "\u0000", "t1")
        core.nav.await("the account's list") { it.selected == sid && it.room == null }
        core.roomRequest.await("no room asked") { it == null }
    }

    /** A thread on screen says nothing of its room: only its own goes, the others when Back shows the room. */
    @Test
    fun aThreadOnScreenTakesItsOwnNotificationOnly() = runBlocking<Unit> {
        val core = core()
        val (sid, _) = signedIn(core)
        core.accounts.value.single().flows.onRoomList(list(1, WALL))
        val room = openRoom(core, sid, "r9")
        val thread = openThread(core, room, "t1")
        platform.shelf.tags += listOf("$sid|r9", "$sid|r9|t1", "$sid|r9|t2")
        thread.screen(true)
        waitUntil("the thread's own") { "$sid|r9|t1" in platform.shelf.cancelled }
        delay(150)
        assertEquals(listOf("$sid|r9|t1"), gone())
        thread.screen(false)
        room.screen(true)
        waitUntil("the room's and its other thread's") { gone().containsAll(listOf("$sid|r9", "$sid|r9|t2")) }
    }

    /**
     * The app was left in a room, and one of the notifications that came since is tapped: the room
     * is on screen until the tapped one's opens, however long that takes, and nobody read it.
     */
    @Test
    fun aRoomOnTheWayToATappedNotificationKeepsItsOwn() = runBlocking<Unit> {
        val core = core(roomWaitMs = 20_000, seenMs = 300)
        val (sid, _) = signedIn(core)
        val entry = core.accounts.value.single()
        // Caught up, so that only the tap holds them back; the view is the test's own.
        entry.watcher.cancel()
        entry.flows.onRoomList(list(1, WALL))
        val room = openRoom(core, sid, "r9")
        core.toBackground()
        platform.shelf.tags += listOf("$sid|r9", "$sid|r9|t1", "$sid|r9|t2")
        core.toForeground()
        room.screen(true)
        delay(50)
        core.openPush(PushTap.ACTION, sid, "r9", "t1")
        core.roomRequest.await("the tap") { it != null }
        delay(600)
        assertEquals("the list is not loaded yet", emptyList<String>(), gone())
        entry.viewFlow.value = RoomListView.EMPTY.copy(revision = 2u, loaded = true, sections = listOf(section("s", row("r9"))))
        val thread = shownThread(core, "t1")
        room.screen(false)
        thread.screen(true)
        waitUntil("the thread's own") { "$sid|r9|t1" in platform.shelf.cancelled }
        delay(600)
        assertEquals(listOf("$sid|r9|t1"), gone())
    }

    /** Without a connection the notification may be the only copy of its message: it waits until the room can show it. */
    @Test
    fun aRoomThatCannotShowTheMessageKeepsItsNotification() = runBlocking<Unit> {
        val core = core()
        val (sid, _) = signedIn(core)
        val entry = core.accounts.value.single()
        entry.flows.onRoomList(list(1, WALL, "r1", caughtUp = false))
        val room = openRoom(core, sid, "r9")
        platform.shelf.tags += listOf("$sid|r9", "$sid|r9|t1")
        room.screen(true)
        delay(300)
        assertEquals("not caught up", emptyList<String>(), gone())
        rooms.last().publish(timeline(saved = true))
        room.timeline.await("the saved rows") { it?.savedRows == true }
        entry.flows.onRoomList(list(2, WALL, "r1"))
        delay(300)
        assertEquals("saved rows", emptyList<String>(), gone())
        rooms.last().publish(timeline())
        waitUntil("the room's and its thread's") { gone().containsAll(listOf("$sid|r9", "$sid|r9|t1")) }
    }

    @Test
    fun notificationsGoWithTheirRoomTheirAccountAndTheSwitch() = runBlocking<Unit> {
        val core = core()
        val (sid, _) = signedIn(core)
        core.accounts.value.single().flows.onRoomList(list(1, WALL))
        val room = openRoom(core, sid, "r9")
        platform.shelf.tags += listOf("$sid|r9", "$sid|r8", "$sid|r9|t0", "$sid|r8|t0", "$sid|r1", "$sid|", "plain")
        // Open is not on screen.
        delay(150)
        assertEquals(emptyList<String>(), gone())
        room.screen(true)
        waitUntil("the room's notification and its thread's cancelled") { gone().containsAll(listOf("$sid|r9", "$sid|r9|t0")) }
        delay(150)
        assertEquals(2, gone().size)
        // The account removed: its notifications go.
        core.removeServer(sid)
        waitUntil("the account's cancelled") { "$sid|r1" in platform.shelf.cancelled && "$sid|" in platform.shelf.cancelled }
        assertTrue("plain" in platform.shelf.tags)
        // The switch off: all go.
        core.setNotifications(false)
        waitUntil("all cancelled") { platform.shelf.tags.isEmpty() }
    }

    /** [entry] signed in, connected and at rest, as far as its state says. */
    private suspend fun online(entry: AccountEntry) =
        setState(entry) { it.copy(phase = AccountPhase.SignedIn, connection = Connection.Online, sync = SyncStatus.Idle) }

    /** Rooms read until [seen], in a list newer than the facade's own. */
    private fun list(revision: Int, seen: Long, vararg rooms: String, caughtUp: Boolean = true, filter: String = "", read: Boolean = true) =
        snapshot(
            1_000uL + revision.toULong(),
            filter,
            section("channels", *rooms.map { row(it, read = read, lastSeen = seen, lastMessage = WALL - 60_000) }.toTypedArray()),
            caughtUp = caughtUp,
        )

    /** [AccountEntry]'s list is [l]; what must not follow has a moment to happen. */
    private suspend fun nothingGoes(entry: AccountEntry, what: String, l: RoomListSnapshot) {
        entry.flows.onRoomList(l)
        entry.view.await(what) { it.revision == l.revision }
        delay(150)
        assertEquals(what, emptyList<String>(), platform.shelf.cancelled.filter { "|" in it })
    }

    @Test
    fun aRoomReadElsewhereLosesItsNotificationAfterTheCatchUp() = runBlocking<Unit> {
        val core = core()
        val sid = withAccount(core)
        val entry = core.accounts.value.single()
        online(entry)
        for (r in listOf("r1", "r2", "r3")) {
            calls.answer = { note(account = sid, room = r) }
            core.pushArrived(emptyMap(), sentMs = WALL - 50_000)
        }
        // Newer than the reading, without a time, and a call's.
        calls.answer = { note(account = sid, room = "r2") }
        core.pushArrived(emptyMap(), sentMs = WALL - 1_000)
        calls.answer = { note(account = sid, room = "r4") }
        core.pushArrived(emptyMap())
        calls.answer = { note(account = sid, room = "r5", call = true) }
        core.pushArrived(emptyMap(), sentMs = WALL - 50_000)
        calls.answer = { note(account = sid, room = null, kind = PushNoteKind.ID_ONLY) }
        core.pushArrived(emptyMap(), sentMs = WALL - 50_000)
        // Another account's, whose id begins alike.
        platform.shelf.tags += "${sid}0|r1"
        platform.shelf.sent["${sid}0|r1"] = WALL - 50_000

        val all = arrayOf("r1", "r2", "r4", "r5")
        val seen = WALL - 40_000
        nothingGoes(entry, "in the background", list(1, seen, *all))
        nothingGoes(entry, "not caught up", list(2, seen, *all, caughtUp = false))
        core.toForeground()
        core.foreground.await("the foreground") { it }
        nothingGoes(entry, "in the foreground, not caught up", list(3, seen, *all, caughtUp = false))
        nothingGoes(entry, "a filter", list(4, seen, *all, filter = "r"))
        nothingGoes(entry, "unread", list(5, seen, *all, read = false))
        setState(entry) { it.copy(sync = SyncStatus.Loading) }
        nothingGoes(entry, "a sync runs", list(6, seen, *all))
        online(entry)
        waitUntil("read elsewhere") { platform.shelf.cancelled.contains("$sid|r1") }
        // A row that turns read while the app is open.
        entry.flows.onRoomList(list(7, seen, *all, "r3"))
        waitUntil("the next room read") { platform.shelf.cancelled.contains("$sid|r3") }
        assertEquals(listOf("$sid|r1", "$sid|r3"), platform.shelf.cancelled.filter { "|" in it })
        assertEquals(setOf("$sid|r2", "$sid|r4", "$sid|r5", "$sid|", "${sid}0|r1"), platform.shelf.tags.toSet())
        // Only the time of the last reading moves: the newer message was read too.
        entry.flows.onRoomList(list(8, WALL, *all))
        waitUntil("the later message read") { platform.shelf.cancelled.contains("$sid|r2") }
        assertEquals(setOf("$sid|r4", "$sid|r5", "$sid|", "${sid}0|r1"), platform.shelf.tags.toSet())
    }

    /** The process that showed them is gone: the notifications say themselves what they hold. */
    @Test
    fun aNewProcessKnowsWhatTheNotificationsHold() = runBlocking<Unit> {
        val core = core()
        val sid = withAccount(core)
        val entry = core.accounts.value.single()
        for ((room, sent) in listOf("r1" to WALL - 50_000, "r2" to WALL - 1_000, "r3" to null)) {
            platform.shelf.tags += "$sid|$room"
            platform.shelf.sent["$sid|$room"] = sent
        }
        online(entry)
        entry.flows.onRoomList(list(1, WALL - 40_000, "r1", "r2", "r3"))
        core.toForeground()
        waitUntil("read elsewhere") { platform.shelf.cancelled.contains("$sid|r1") }
        assertEquals(setOf("$sid|r2", "$sid|r3"), platform.shelf.tags.toSet())
    }

    @Test
    fun theSectionListsSignedInAccounts() = runBlocking<Unit> {
        val core = core()
        val sid = withAccount(core)
        val entry = core.accounts.value.single()
        assertTrue(core.pushSection.first().accounts.isEmpty())
        setState(entry) { it.copy(phase = AccountPhase.SignedIn, push = PushState(PushStatus.REGISTERED, true)) }
        val line = withTimeout(10_000) { core.pushSection.first { it.accounts.isNotEmpty() } }.accounts.single()
        assertEquals(sid, line.serverId)
        assertEquals("mobile.push.state_registered", line.state.key)
        assertEquals("mobile.push.official_gateway", line.gatewayNote?.key)
    }
}
