package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.HostLibrary
import io.github.sokolcloud.rustket.RestStub
import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.Account
import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.NameCheck
import io.github.sokolcloud.rustket.ffi.NewRoom
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.RoomKind
import io.github.sokolcloud.rustket.ffi.RoomObserver
import io.github.sokolcloud.rustket.ffi.Rustket
import io.github.sokolcloud.rustket.ffi.UserCard
import io.github.sokolcloud.rustket.ffi.UserRef
import io.github.sokolcloud.rustket.ffi.VideoCallLink
import io.github.sokolcloud.rustket.ffi.VideoCallOptions
import io.github.sokolcloud.rustket.waitUntil
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

/**
 * [AppCore]'s video calls over a real `Rustket` and the REST stub, the calls themselves answered
 * here: a joined call's address waits for the activity, is taken once, replaced by a newer one,
 * opened only for the newest tap, dropped when that tap is too long ago, at a sign-out and at the account's removal, and is written nowhere;
 * the start sheet over the room and its end with the navigation.
 */
class CallsCoreTest {
    private val stubs = CopyOnWriteArrayList<RestStub>()
    private val rustkets = CopyOnWriteArrayList<Rustket>()
    private val rooms = ConcurrentHashMap<String, FakeRoom>()
    private val asked = CopyOnWriteArrayList<String>()
    private val logged = CopyOnWriteArrayList<String>()
    @Volatile private var ahead = 0L
    @Volatile private var embedded = false
    @Volatile private var start: suspend () -> String = { "new" }
    @Volatile private var url: suspend (String) -> String = { "$ADDRESS/$it?jwt=secret" }
    private lateinit var core: AppCore

    private val starts = object : StartCalls {
        override suspend fun openTarget(account: Account, target: AppTarget, observer: RoomObserver): RoomHandle {
            val rid = (target as? AppTarget.Room)?.rid ?: throw FfiException.UnknownRoom()
            return room(rid).also { it.observer = observer }
        }

        override suspend fun openThread(account: Account, rid: String, tmid: String, observer: RoomObserver): RoomHandle =
            throw AssertionError("no thread")

        override suspend fun createRoom(account: Account, room: NewRoom): String = throw AssertionError("no create")

        override suspend fun checkRoomName(account: Account, name: String): NameCheck = throw AssertionError("no check")

        override suspend fun userCard(account: Account, who: UserRef, rid: String?): UserCard = throw AssertionError("no card")
    }

    private val calls = object : CallCalls {
        override suspend fun options(rid: String): VideoCallOptions {
            asked += "options:$rid"
            return VideoCallOptions(mic = true, cam = true, embedded = embedded)
        }

        override suspend fun start(rid: String): String {
            asked += "start:$rid"
            return start()
        }

        override suspend fun join(callId: String, mic: Boolean, cam: Boolean): VideoCallLink {
            asked += "join:$callId:$mic:$cam"
            return VideoCallLink(url(callId), embedded)
        }
    }

    private fun room(rid: String): FakeRoom = rooms.getOrPut(rid) { FakeRoom().apply { roomId = rid } }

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

    private fun loginStub() = RestStub().apply {
        route("POST", "/api/v1/login", RestStub.Reply.fixture(200, "login_success.json"))
        route("POST", "/api/v1/logout", RestStub.Reply.json(200, """{"status":"success","data":{}}"""))
    }.also { stubs += it }

    private suspend fun signedIn(handedMs: Long = 20): String {
        val s = loginStub()
        val r = Rustket.withMemorySecrets(HostLibrary.tempDirs()).also { rustkets += it }
        core = AppCore(
            r,
            debug = false,
            clock = { System.nanoTime() / 1_000_000 + ahead },
            log = { logged += it },
            searchPauseMs = 20,
            messageSearchPauseMs = 20,
            startCalls = starts,
            callCalls = { calls },
            callLookMs = 20,
            callHandedMs = handedMs,
        )
        core.launch()
        core.toForeground()
        core.lifecycle.state.await("started") { it == StartState.Started }
        core.probe(s.url).use { core.addServer(it) }
        signIn()
        return core.accounts.value.single().serverId
    }

    private suspend fun signIn(entry: AccountEntry = core.accounts.value.single()) {
        entry.timed.await("options") { it.snapshot.phase is AccountPhase.SignedOut && it.snapshot.login?.options != null }
        core.loginPassword(entry.serverId, "alice", "alicepass")
        entry.timed.await("signed in") { it.snapshot.phase == AccountPhase.SignedIn }
    }

    private suspend fun onScreen(id: String, rid: String): RoomSession {
        core.openTarget(id, AppTarget.Room(rid), rid)
        core.nav.await("room $rid") { it.room == OpenRoom(id, rid) && it.opening == null }
        val s = core.session.await("its session") { it?.key == OpenRoom(id, rid) }!!
        s.phase.await("open") { it == RoomPhase.Open }
        return s
    }

    private fun model(): CallsModel = core.accounts.value.single().calls

    /** Joins [callId] and returns its address as held for the activity. */
    private suspend fun held(id: String, callId: String): CallOpen {
        model().join(OpenRoom(id, "A"), callId)
        return core.callOpen.await("the address of $callId") { it?.url?.startsWith("$ADDRESS/$callId?") == true }!!
    }

    private fun notices(key: String) = core.messages.value.count { it.text.key == key }

    @Test
    fun aJoinedCallsAddressIsTakenOnceAndReplacedByANewerOne() = runBlocking<Unit> {
        val id = signedIn()
        onScreen(id, "A")
        val first = held(id, "a")
        assertEquals("$ADDRESS/a?jwt=secret", first.url)
        // The switches of a card: whatever a sheet has.
        assertEquals(listOf("join:a:true:false"), asked.toList())
        val second = held(id, "b")
        // The older one is gone: nothing to take.
        assertNull(core.takeCall(first))
        assertSame(second, core.callOpen.value)
        assertSame(second, core.takeCall(second))
        assertNull(core.callOpen.value)
        assertNull(core.takeCall(second))
        // Joined again: a new address, taken as the first.
        model().joining.await("Join is free") { it.isEmpty() }
        val again = held(id, "b")
        assertSame(again, core.takeCall(again))
        assertTrue(core.messages.value.isEmpty())
        // The hint of the server's own page: once per run.
        assertTrue(core.takeCallHint())
        assertFalse(core.takeCallHint())
    }

    @Test
    fun onlyTheNewestTapsCallOpensInEitherOrderOfTheAnswers() = runBlocking<Unit> {
        val id = signedIn()
        onScreen(id, "A")
        val key = OpenRoom(id, "A")
        val gates = ConcurrentHashMap<String, CompletableDeferred<Unit>>()
        url = { gates.getValue(it).await(); "$ADDRESS/$it?jwt=secret" }
        suspend fun both() {
            for (c in listOf("a", "b")) {
                gates[c] = CompletableDeferred()
                model().join(key, c)
            }
        }
        both()
        gates.getValue("b").complete(Unit)
        val b = core.callOpen.await("b") { it != null }!!
        assertEquals("$ADDRESS/b?jwt=secret", b.url)
        assertSame(b, core.takeCall(b))
        // The one tapped first is answered last.
        gates.getValue("a").complete(Unit)
        model().joining.await("both ended") { it.isEmpty() }
        assertNull(core.callOpen.value)
        // Answered first.
        both()
        gates.getValue("a").complete(Unit)
        model().joining.await("a ended") { it == setOf("b") }
        assertNull(core.callOpen.value)
        gates.getValue("b").complete(Unit)
        val again = core.callOpen.await("b again") { it != null }!!
        assertEquals("$ADDRESS/b?jwt=secret", again.url)
        // A newer tap between the holding and the taking.
        gates["c"] = CompletableDeferred()
        model().join(key, "c")
        assertNull(core.takeCall(again))
        gates.getValue("c").complete(Unit)
        val c = core.callOpen.await("c") { it != null }!!
        assertSame(c, core.takeCall(c))
        // a itself, tapped again, opens.
        val a = held(id, "a")
        assertSame(a, core.takeCall(a))
        assertTrue(core.messages.value.isEmpty())
    }

    /** Two cards tapped a, b, a while both are asked for: a opens, and b's Join is free at once. */
    @Test
    fun aCallTappedAgainWhileItIsAskedForIsTheNewestOne() = runBlocking<Unit> {
        val id = signedIn(handedMs = 3_600_000)
        onScreen(id, "A")
        val key = OpenRoom(id, "A")
        val gates = mapOf("a" to CompletableDeferred<Unit>(), "b" to CompletableDeferred())
        url = { gates.getValue(it).await(); "$ADDRESS/$it?jwt=secret" }
        for (c in listOf("a", "b", "a")) model().join(key, c)
        gates.getValue("b").complete(Unit)
        model().joining.await("b ended") { it == setOf("a") }
        assertNull(core.callOpen.value)
        gates.getValue("a").complete(Unit)
        val a = core.callOpen.await("a") { it != null }!!
        assertEquals("$ADDRESS/a?jwt=secret", a.url)
        assertSame(a, core.takeCall(a))
        assertEquals(listOf("join:a:true:false", "join:b:true:false"), asked.sorted())
        assertTrue(core.messages.value.isEmpty())
    }

    /** Join on the new card, then "Video call" again, before the start is answered: the join takes that tap and opens. */
    @Test
    fun aJoinTakesTheNewerTapOfTheStartOfItsCall() = runBlocking<Unit> {
        val id = signedIn()
        onScreen(id, "A")
        val key = OpenRoom(id, "A")
        val starting = CompletableDeferred<String>()
        val gate = CompletableDeferred<Unit>()
        start = { starting.await() }
        url = { gate.await(); "$ADDRESS/$it?jwt=secret" }
        core.openCall(key)
        model().sheet.await("options") { it.asked is CallAsked.Options }
        model().start()
        model().closeUnless { false }
        model().join(key, "new")
        core.openCall(key)
        assertTrue(model().sheet.value.busy)
        starting.complete("new")
        model().sheet.await("closed") { !it.open }
        gate.complete(Unit)
        val open = core.callOpen.await("the address") { it != null }!!
        assertSame(open, core.takeCall(open))
        assertEquals(1, asked.count { it.startsWith("join") })
        assertTrue(core.messages.value.isEmpty())
    }

    /** A start whose sheet the navigation closed opens nothing: the join tapped before it opens, without waiting for its answer. */
    @Test
    fun aStartLeftWithoutItsSheetDropsNoOlderJoin() = runBlocking<Unit> {
        val id = signedIn()
        onScreen(id, "A")
        val key = OpenRoom(id, "A")
        val gate = CompletableDeferred<Unit>()
        url = { gate.await(); "$ADDRESS/$it?jwt=secret" }
        val starting = CompletableDeferred<String>()
        start = { starting.await() }
        model().join(key, "a")
        core.openCall(key)
        model().sheet.await("options") { it.asked is CallAsked.Options }
        model().start()
        model().closeUnless { false }
        gate.complete(Unit)
        val open = core.callOpen.await("a") { it != null }!!
        assertEquals("$ADDRESS/a?jwt=secret", open.url)
        assertSame(open, core.takeCall(open))
        starting.complete("new")
        core.messages.await("the start's end") { it.isNotEmpty() }
        assertEquals(listOf("join:a:true:false"), asked.filter { it.startsWith("join") })
    }

    /** a opened, then b and a again within a's pause: a opens again, b does not. */
    @Test
    fun aCallTappedAgainInItsPauseAfterAnotherOneOpensAgain() = runBlocking<Unit> {
        val id = signedIn(handedMs = 3_600_000)
        onScreen(id, "A")
        val key = OpenRoom(id, "A")
        val first = held(id, "a")
        assertSame(first, core.takeCall(first))
        // Still the newest: refused.
        model().join(key, "a")
        val gates = mapOf("a" to CompletableDeferred<Unit>(), "b" to CompletableDeferred())
        url = { gates.getValue(it).await(); "$ADDRESS/$it?jwt=again" }
        model().join(key, "b")
        model().join(key, "a")
        gates.getValue("b").complete(Unit)
        model().joining.await("b ended") { it == setOf("a") }
        assertNull(core.callOpen.value)
        gates.getValue("a").complete(Unit)
        val again = core.callOpen.await("a again") { it != null }!!
        assertEquals("$ADDRESS/a?jwt=again", again.url)
        assertSame(again, core.takeCall(again))
        assertEquals(listOf("join:a:true:false", "join:a:true:false", "join:b:true:false"), asked.sorted())
        assertTrue(core.messages.value.isEmpty())
    }

    /** The card's Join was handed over, "Video call" tapped before the activity took it: the start's answer joins anew. */
    @Test
    fun aStartWithTheNewerTapJoinsAnewAfterItsCardsJoinWasHandedOver() = runBlocking<Unit> {
        val id = signedIn(handedMs = 3_600_000)
        onScreen(id, "A")
        val key = OpenRoom(id, "A")
        val starting = CompletableDeferred<String>()
        start = { starting.await() }
        core.openCall(key)
        model().sheet.await("options") { it.asked is CallAsked.Options }
        model().start()
        model().closeUnless { false }
        val card = held(id, "new")
        core.openCall(key)
        assertNull(core.takeCall(card))
        starting.complete("new")
        val open = core.callOpen.await("the address") { it != null }!!
        assertTrue(open.started)
        assertSame(open, core.takeCall(open))
        model().sheet.await("closed") { !it.open }
        assertEquals(2, asked.count { it.startsWith("join:new") })
        assertTrue(core.messages.value.isEmpty())
    }

    /** The newest tap failed: the call tapped before it, still being joined, opens, within its own tap's time. */
    @Test
    fun theNewestJoinStillRunningOpensWhenANewerTapFailed() = runBlocking<Unit> {
        val id = signedIn()
        onScreen(id, "A")
        val key = OpenRoom(id, "A")
        val gates = ConcurrentHashMap<String, CompletableDeferred<Unit>>()
        url = { gates.getValue(it).await(); "$ADDRESS/$it?jwt=secret" }
        suspend fun failed(vararg before: String) {
            for (c in before.toList() + "bad") {
                gates[c] = CompletableDeferred()
                model().join(key, c)
                // The older tap is older by the clock too.
                ahead += 40_000
            }
            gates.getValue("bad").completeExceptionally(FfiException.Refused(Refusal.CALL_OVER))
            model().joining.await("bad ended") { "bad" !in it }
        }
        failed("x", "a")
        ahead -= 80_000
        gates.getValue("x").complete(Unit)
        model().joining.await("x ended") { it == setOf("a") }
        assertNull(core.callOpen.value)
        gates.getValue("a").complete(Unit)
        val a = core.callOpen.await("a") { it != null }!!
        assertEquals("$ADDRESS/a?jwt=secret", a.url)
        assertSame(a, core.takeCall(a))
        assertEquals(0, notices("mobile.call.expired"))
        // The failure gives the older tap no new time: 80 s after it.
        model().joining.await("free") { it.isEmpty() }
        failed("c")
        gates.getValue("c").complete(Unit)
        core.messages.await("too old") { m -> m.any { it.text == text("mobile.call.expired") } }
        assertNull(core.callOpen.value)
    }

    /** An address that did not open: the join tapped before it, still running, opens. */
    @Test
    fun anAddressThatDidNotOpenStopsCounting() = runBlocking<Unit> {
        val id = signedIn(handedMs = 3_600_000)
        onScreen(id, "A")
        val key = OpenRoom(id, "A")
        val gates = ConcurrentHashMap<String, CompletableDeferred<Unit>>()
        val bad = "javascript:alert"
        val addresses = ConcurrentHashMap<String, String>()
        url = { gates[it]?.await(); "${addresses[it] ?: ADDRESS}/$it" }
        // The address of the newer call, and each way it goes.
        val ways = listOf<Pair<String, suspend (CallOpen) -> Unit>>(
            bad to { assertNull(core.takeCall(it)) },
            ADDRESS to { assertSame(it, core.takeCall(it)); core.callNotOpened(it) },
            ADDRESS to { ahead += CallRules.OPEN_MS + 1; core.callOpen.await("taken by nobody") { o -> o == null }; ahead = 0 },
            // Replaced by a third one's, which does not open either.
            ADDRESS to {
                addresses["third"] = bad
                model().join(key, "third")
                val third = core.callOpen.await("third") { o -> o != null && o !== it }!!
                assertNull(core.takeCall(third))
            },
            // Not taken for a tap whose join then fails.
            ADDRESS to {
                val gate = CompletableDeferred<Unit>()
                gates["fails"] = gate
                model().join(key, "fails")
                assertNull(core.takeCall(it))
                gate.completeExceptionally(FfiException.Timeout())
                model().joining.await("failed") { j -> "fails" !in j }
            },
        )
        for ((i, way) in ways.withIndex()) {
            val (address, end) = way
            val older = "older$i"
            gates[older] = CompletableDeferred()
            addresses["newer$i"] = address
            model().join(key, older)
            model().join(key, "newer$i")
            end(core.callOpen.await("newer$i") { it != null }!!)
            gates.getValue(older).complete(Unit)
            val open = core.callOpen.await(older) { it != null }!!
            assertEquals("$ADDRESS/$older", open.url)
            assertSame(open, core.takeCall(open))
        }
    }

    /** An address waiting at its account's sign-out goes with its tap: the other account's older join opens. */
    @Test
    fun aSignOutsWaitingAddressStopsCountingForTheOtherAccount() = runBlocking<Unit> {
        val id = signedIn(handedMs = 3_600_000)
        val stub = loginStub()
        core.probe(stub.url).use { core.addServer(it) }
        val second = core.accounts.value.single { it.serverId != id }
        signIn(second)
        val gate = CompletableDeferred<Unit>()
        url = { if (it == "older") gate.await(); "$ADDRESS/$it" }
        core.accounts.value.single { it.serverId == id }.calls.join(OpenRoom(id, "A"), "older")
        second.calls.join(OpenRoom(second.serverId, "A"), "newer")
        core.callOpen.await("newer") { it != null }
        // The older address comes the moment the newer one is dropped, on the dropping thread's time.
        val dropped = launch(Dispatchers.Unconfined) {
            core.callOpen.first { it == null }
            gate.complete(Unit)
            Thread.sleep(200)
        }
        core.logout(second.serverId)
        dropped.join()
        val open = core.callOpen.await("older") { it != null }!!
        assertEquals("$ADDRESS/older", open.url)
        assertSame(open, core.takeCall(open))
    }

    /** The age counts from the tap: an answer read much later opens nothing. */
    @Test
    fun anAnswerLongAfterItsTapOpensNothing() = runBlocking<Unit> {
        val id = signedIn()
        onScreen(id, "A")
        val gate = CompletableDeferred<Unit>()
        url = { gate.await(); "$ADDRESS/$it?jwt=secret" }
        model().join(OpenRoom(id, "A"), "a")
        waitUntil("asked") { "join:a:true:false" in asked }
        ahead += CallRules.OPEN_MS + 1
        gate.complete(Unit)
        core.messages.await("said") { m -> m.any { it.text == text("mobile.call.expired") } }
        assertNull(core.callOpen.value)
        val next = held(id, "b")
        assertSame(next, core.takeCall(next))
        // A start in front of a waiting person has longer.
        val starting = CompletableDeferred<String>()
        start = { starting.await() }
        core.openCall(OpenRoom(id, "A"))
        model().sheet.await("options") { it.asked is CallAsked.Options }
        model().start()
        ahead += CallRules.OPEN_MS + 1
        starting.complete("mine")
        val mine = core.callOpen.await("the started call") { it != null }!!
        assertSame(mine, core.takeCall(mine))
        assertEquals(1, notices("mobile.call.expired"))
    }

    @Test
    fun anAddressNobodyTookOrOneThatIsNoWebAddressIsDroppedWithASentence() = runBlocking<Unit> {
        val id = signedIn()
        onScreen(id, "A")
        // Not old: it stays over several checks (one each 20 ms).
        held(id, "a")
        ahead += CallRules.OPEN_MS - 30_000
        val open = held(id, "b")
        delay(200)
        assertSame(open, core.callOpen.value)
        ahead += CallRules.OPEN_MS + 1
        core.callOpen.await("dropped") { it == null }
        core.messages.await("said") { m -> m.count { it.text == text("mobile.call.expired") } == 1 }
        assertNull(core.takeCall(open))

        url = { "javascript:alert('$it')" }
        model().join(OpenRoom(id, "A"), "c")
        val bad = core.callOpen.await("the bad address") { it != null }!!
        assertNull(core.takeCall(bad))
        val refused = text("mobile.report.failed_why", "failed" to text("videoconf.join_failed"), "why" to text("videoconf.bad_url"))
        core.messages.await("refused") { m -> m.any { it.text == refused } }
        core.callNotOpened(bad)
        core.messages.await("no app") { m -> m.any { it.text == text("mobile.room.no_app_for_link") } }
        assertEquals(1, notices("mobile.call.expired"))
        // The next one opens; no notice or log line held an address.
        url = { "$ADDRESS/$it?jwt=secret" }
        val good = held(id, "d")
        assertSame(good, core.takeCall(good))
        for (out in logged + core.messages.value.map { it.text.toString() } + listOf(good.toString(), model().toString())) {
            for (secret in listOf("jwt", "secret", "meet.example.com", "javascript")) assertFalse(out, out.contains(secret))
        }
    }

    @Test
    fun aSignOutAndTheAccountsRemovalDropTheAddressAndTheSheet() = runBlocking<Unit> {
        val id = signedIn()
        val key = OpenRoom(id, "A")
        onScreen(id, "A")
        val gate = CompletableDeferred<Unit>()
        held(id, "a")
        url = { gate.await(); "$ADDRESS/$it?jwt=secret" }
        model().join(key, "late")
        waitUntil("asked") { "join:late:true:false" in asked }
        core.openCall(key)
        assertTrue(model().sheet.value.open)
        core.logout(id)
        core.accounts.value.single().timed.await("signed out") { it.snapshot.phase is AccountPhase.SignedOut }
        core.callOpen.await("dropped") { it == null }
        assertFalse(model().sheet.value.open)
        assertTrue(model().joining.value.isEmpty())
        // Signed in again: the answer from before opens nothing, the next one does.
        signIn()
        gate.complete(Unit)
        val next = held(id, "b")
        assertSame(next, core.callOpen.value)
        core.removeServer(id)
        waitUntil("removed") { core.accounts.value.isEmpty() }
        core.callOpen.await("dropped with the account") { it == null }
        assertNull(core.takeCall(next))
        assertFalse(logged.any { "jwt" in it })
        assertEquals(0, notices("mobile.call.expired"))
    }

    @Test
    fun theSheetIsOpenedForItsRoomAndClosesWithTheNavigation() = runBlocking<Unit> {
        val id = signedIn()
        val key = OpenRoom(id, "A")
        val s = onScreen(id, "A")
        room("A").publish(timeline(message("m", 1)).copy(header = header(kind = RoomKind.Direct)))
        s.view.await("view") { it.messages == 1 }
        core.openCall(OpenRoom("gone", "A"))
        assertFalse(model().sheet.value.open)
        core.openCall(key)
        val sheet = model().sheet.value
        assertEquals(listOf(key, true, core.nav.value), listOf(sheet.room, sheet.direct, sheet.over))
        assertEquals("room", sheet.name)
        model().sheet.await("options") { it.asked is CallAsked.Options }
        // The navigation as it was: the sheet stays. A change closes it; its start ends, unjoined.
        core.closeCard()
        assertTrue(model().sheet.value.open)
        val starting = CompletableDeferred<String>()
        start = { starting.await() }
        model().start()
        core.openDetails(key)
        model().sheet.await("closed by the navigation") { !it.open }
        starting.complete("left")
        core.messages.await("said") { m -> m.any { it.text == text("mobile.call.started") } }
        // From the details: started, joined, its address held.
        start = { "next" }
        core.openCall(key)
        model().sheet.await("options again") { it.asked is CallAsked.Options }
        model().start()
        val open = core.callOpen.await("the address") { it != null }!!
        assertTrue(open.started)
        assertEquals(listOf("join:next:true:false"), asked.filter { it.startsWith("join") })
    }

    private companion object {
        const val ADDRESS = "https://meet.example.com/r"
    }
}
