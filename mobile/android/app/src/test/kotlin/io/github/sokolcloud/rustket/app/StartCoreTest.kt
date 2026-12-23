package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.HostLibrary
import io.github.sokolcloud.rustket.RestStub
import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.Account
import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.BlockKind
import io.github.sokolcloud.rustket.ffi.MentionKind
import io.github.sokolcloud.rustket.ffi.MentionRef
import io.github.sokolcloud.rustket.ffi.NameCheck
import io.github.sokolcloud.rustket.ffi.NewRoom
import io.github.sokolcloud.rustket.ffi.RichText
import io.github.sokolcloud.rustket.ffi.RoomObserver
import io.github.sokolcloud.rustket.ffi.RoomTarget
import io.github.sokolcloud.rustket.ffi.Rustket
import io.github.sokolcloud.rustket.waitUntil
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeout
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

/**
 * [AppCore]'s wiring of what was found and what is started, over a real `Rustket` and the REST
 * stub, with the facade's `open_target` and `create_room` answered by fakes ([StartCalls]): the
 * handle an open answered is the room session's, an answer after the screen was left is closed,
 * a created room opens, the join bar reaches the handle, a mention's tap reaches the open, Start
 * opens once, and a new room's form restored after a process death comes back.
 */
class StartCoreTest {
    private val stubs = CopyOnWriteArrayList<RestStub>()
    private val rustkets = CopyOnWriteArrayList<Rustket>()

    /** Every target opened, with the "Opening…" title on screen when it was asked. */
    private val targets = CopyOnWriteArrayList<RoomTarget>()
    private val titles = CopyOnWriteArrayList<String>()
    private val creates = CopyOnWriteArrayList<NewRoom>()
    @Volatile private var openAnswer: suspend (AppTarget, RoomObserver) -> RoomHandle = { _, _ -> throw AssertionError("no open expected") }
    @Volatile private var createAnswer: suspend (NewRoom) -> String = { "R9" }
    private lateinit var core: AppCore

    private val calls = object : StartCalls {
        override suspend fun openTarget(account: Account, target: AppTarget, observer: RoomObserver): RoomHandle {
            targets += target.ffi()
            titles += core.nav.value.opening?.title.orEmpty()
            return openAnswer(target, observer)
        }

        override suspend fun createRoom(account: Account, room: NewRoom): String {
            creates += room
            return createAnswer(room)
        }

        // The facade's own check (the stub answers the server's part).
        override suspend fun checkRoomName(account: Account, name: String): NameCheck = StartCalls.FFI.checkRoomName(account, name)
    }

    private fun stub() = RestStub().apply {
        route("POST", "/api/v1/login", RestStub.Reply.fixture(200, "login_success.json"))
        route("POST", "/api/v1/logout", RestStub.Reply.json(200, """{"status":"success","data":{}}"""))
        route("GET", "/api/v1/rooms.nameExists", RestStub.Reply.json(200, """{"exists":false,"success":true}"""))
    }.also { stubs += it }

    private fun core(r: Rustket) = AppCore(r, debug = false, clock = { System.nanoTime() / 1_000_000 }, log = {}, searchPauseMs = 20, startCalls = calls)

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
        }
    }

    private suspend fun signIn(entry: AccountEntry) {
        entry.timed.await("options") { it.snapshot.phase is AccountPhase.SignedOut && it.snapshot.login?.options != null }
        core.loginPassword(entry.serverId, "alice", "alicepass")
        entry.timed.await("signed in") { it.snapshot.phase == AccountPhase.SignedIn }
        entry.inFlight.await("idle") { it == 0 }
        // The user's own name, as the room's session and the tap rules read it.
        entry.infoFlow.await("the user's name") { it.username == "alice" }
    }

    /** A signed-in core over a fresh stub. */
    private suspend fun signedIn(): AccountEntry {
        val s = stub()
        val r = Rustket.withMemorySecrets(HostLibrary.tempDirs()).also { rustkets += it }
        core = core(r)
        core.launch()
        // As an activity's start: the core starts suspended (a process may be started for a push).
        core.toForeground()
        core.lifecycle.state.await("started") { it == StartState.Started }
        core.probe(s.url).use { core.addServer(it) }
        val entry = core.accounts.value.single()
        signIn(entry)
        return entry
    }

    private fun room(rid: String) = FakeRoom().apply { roomId = rid }

    @Test
    fun theOpenedHandleIsTheRoomSessionsWhichJoinsThroughItAndDetachesItOnce() = runBlocking<Unit> {
        val id = signedIn().serverId
        val room = room("R7")
        openAnswer = { _, observer ->
            room.observer = observer
            room
        }
        core.openTarget(id, AppTarget.Room("R7"), "A room")
        core.nav.await("the room") { it.room == OpenRoom(id, "R7") && it.opening == null }
        val session = core.session.await("its session") { it?.key == OpenRoom(id, "R7") }!!
        session.phase.await("open") { it == RoomPhase.Open }
        assertTrue(session.fromTarget)
        assertEquals(listOf<RoomTarget>(RoomTarget.Room("R7")), targets.toList())
        assertEquals(listOf("A room"), titles.toList())
        // The join bar's call reaches the handle the open answered.
        session.joining.join(null)
        session.joining.busy.await("joined") { !it }
        assertEquals(listOf("join:-"), room.calls.filter { it.startsWith("join:") })
        // Left: the handle goes, once.
        core.back(Screen.Room(id, "R7"))
        waitUntil("detached") { room.calls.contains("detach") }
        assertEquals(1, room.calls.count { it == "detach" })
        assertEquals(1, targets.size)
    }

    @Test
    fun anOpenThatAnswersAfterItsScreenWasLeftIsClosed() = runBlocking<Unit> {
        val id = signedIn().serverId
        val late = room("R8")
        val entered = CompletableDeferred<Unit>()
        val gate = CompletableDeferred<Unit>()
        openAnswer = { _, _ ->
            entered.complete(Unit)
            withContext(NonCancellable) { gate.await() }
            late
        }
        core.openTarget(id, AppTarget.User("bob"), "Bob")
        val opening = core.nav.await("opening") { it.opening != null }.opening!!
        withTimeout(10_000) { entered.await() }
        core.back(Screen.Opening(id, opening))
        core.nav.await("left") { it.opening == null }
        gate.complete(Unit)
        waitUntil("late handle detached") { late.calls.contains("detach") }
        assertNull(core.nav.value.room)
        assertEquals(listOf<RoomTarget>(RoomTarget.User("bob")), targets.toList())
    }

    @Test
    fun aCreatedRoomOpensByItsIdWithItsNameAsTheTitle() = runBlocking<Unit> {
        val id = signedIn().serverId
        val room = room("R9")
        openAnswer = { _, observer ->
            room.observer = observer
            room
        }
        core.openNew(id, NewKind.CHANNEL)
        val screen = core.newScreen.await("the form") { it is NewScreen.Room } as NewScreen.Room
        screen.form.name("new-room")
        screen.form.state.await("checked") { FormRules.canCreate(it) }
        screen.form.create()
        core.nav.await("the new room") { it.room == OpenRoom(id, "R9") && it.create == null && it.opening == null }
        core.session.await("its session") { it?.key == OpenRoom(id, "R9") }!!.phase.await("open") { it == RoomPhase.Open }
        assertEquals("new-room", creates.single().name)
        assertEquals(listOf<RoomTarget>(RoomTarget.Room("R9")), targets.toList())
        assertEquals(listOf("new-room"), titles.toList())
    }

    @Test
    fun startOpensOnceAlsoOnADoubleTap() = runBlocking<Unit> {
        val id = signedIn().serverId
        val room = room("R5")
        // Answered after the second tap: at once, the open on screen could be over before it.
        val gate = CompletableDeferred<Unit>()
        openAnswer = { _, observer ->
            gate.await()
            room.observer = observer
            room
        }
        core.openNew(id, NewKind.DIRECT)
        val screen = core.newScreen.await("the screen") { it is NewScreen.Direct } as NewScreen.Direct
        screen.picker.choose(Chosen("bob", "Bob"))
        core.startDirect()
        val first = core.nav.value.opening
        // A second tap at once: the screen is gone already, the open on screen stays the first.
        core.startDirect()
        assertEquals(first, core.nav.value.opening)
        gate.complete(Unit)
        core.nav.await("the room") { it.room == OpenRoom(id, "R5") && it.create == null }
        core.session.await("its session") { it?.key == OpenRoom(id, "R5") }!!.phase.await("open") { it == RoomPhase.Open }
        assertEquals(listOf<RoomTarget>(RoomTarget.User("bob")), targets.toList())
    }

    @Test
    fun aMentionsTapOpensTheFacadesTargetTheUsersOwnOpensNothing() = runBlocking<Unit> {
        val id = signedIn().serverId
        val room = room("D1")
        openAnswer = { _, observer ->
            room.observer = observer
            room
        }
        val runs = RichRules.blocks(
            RichText(
                listOf(
                    block(
                        BlockKind.Paragraph,
                        0,
                        span("@bob", mention = MentionRef(MentionKind.USER, "bob")),
                        span(" "),
                        span("@alice", mention = MentionRef(MentionKind.USER, "alice")),
                    ),
                ),
            ),
            core.me(id),
        ) { "" }.single().runs
        assertNull(runs[2].target)
        // Even a target that names the user (the directory, the search) opens nothing.
        core.openTarget(id, AppTarget.User("Alice"), "Alice")
        assertNull(core.nav.value.opening)
        core.openTarget(id, runs[0].target!!, runs[0].text)
        core.nav.await("the room") { it.room == OpenRoom(id, "D1") }
        assertEquals(listOf<RoomTarget>(RoomTarget.User("bob")), targets.toList())
    }

    @Test
    fun aFormRestoredBeforeItsAccountComesBackWithItsFieldsAndIsCheckedOnceSignedIn() = runBlocking<Unit> {
        val s = stub()
        val dirs = HostLibrary.tempDirs()
        val first = Rustket.withMemorySecrets(dirs)
        val id = try {
            val c1 = core(first)
            c1.launch()
            // As an activity's start: the core starts suspended (a process may be started for a push).
            c1.toForeground()
            c1.lifecycle.state.await("started") { it == StartState.Started }
            c1.probe(s.url).use { c1.addServer(it) }
            // The process ends in the background: the suspension writes the config, which a
            // change only queues for the writer.
            first.suspend()
            c1.accounts.value.single().serverId
        } finally {
            first.close()
        }
        // A new process over the same directories: the application starts the core, then the
        // activity restores the saved navigation before the accounts are there.
        val r = Rustket.withMemorySecrets(dirs).also { rustkets += it }
        core = core(r)
        core.launch()
        // As an activity's start: the core starts suspended (a process may be started for a push).
        core.toForeground()
        val fields = FormFields("abc", "a topic", listOf(Chosen("ann", "Ann")), readOnly = true, broadcast = false)
        core.restoreNav(SavedNav(id, null, null, create = OpenNew(id, NewKind.CHANNEL), form = fields))
        core.lifecycle.state.await("started") { it == StartState.Started }
        val entry = core.accounts.await("the account") { it.isNotEmpty() }.single()
        val screen = core.newScreen.await("the form's model") { it != null } as NewScreen.Room
        assertEquals(fields, screen.form.fields())
        // Signed in again: the restored name is checked, never answered "not signed in".
        signIn(entry)
        val st = screen.form.state.await("checked") { it.nameState is NameState.Checked || it.nameState is NameState.Failed }
        assertEquals(NameState.Checked("abc", NameCheck.OK), st.nameState)
        assertEquals(OpenNew(id, NewKind.CHANNEL), core.nav.value.create)
    }
}
