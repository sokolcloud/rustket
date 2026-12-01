package io.github.sokolcloud.rustket

import io.github.sokolcloud.rustket.ffi.AccountNotice
import io.github.sokolcloud.rustket.ffi.AccountObserver
import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.AccountSnapshot
import io.github.sokolcloud.rustket.ffi.AuthRejection
import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LogLevel
import io.github.sokolcloud.rustket.ffi.RoomListSnapshot
import java.util.UUID
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeoutOrNull
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Before
import org.junit.Test

/** AccountObserver through the bindings, and AccountFlows, on an account of a REST stub. */
class ObserverTest {
    private var world: StubWorld? = null
    private val w get() = checkNotNull(world)

    @Before
    fun start() {
        HostLibrary.assume()
        HostLibrary.assumeNoProxyFor127()
        world = StubWorld()
    }

    @After
    fun stop() {
        world?.close()
    }

    /** Records every callback with the name of the thread it came on. */
    private open class Recorder : AccountObserver {
        val states = CopyOnWriteArrayList<AccountSnapshot>()
        val lists = CopyOnWriteArrayList<RoomListSnapshot>()
        val notices = CopyOnWriteArrayList<AccountNotice>()
        val threads = CopyOnWriteArrayList<String>()
        val nativeThreads = CopyOnWriteArrayList<String?>()

        private fun record() {
            threads += Thread.currentThread().name
            // A failed call is recorded, so the name check below fails instead of skipping.
            nativeThreads += runCatching { nativeThreadName() }.getOrElse { "failed: ${it.message}" }
        }

        override fun onState(state: AccountSnapshot) {
            record()
            states += state
        }

        override fun onRoomList(list: RoomListSnapshot) {
            record()
            lists += list
        }

        override fun onNotice(notice: AccountNotice) {
            record()
            notices += notice
        }
    }

    private fun wrongPassword() {
        w.logins += RestStub.Reply.fixture(401, "login_unauthorized.json")
    }

    @Test
    fun callbacksComeOnTheCallbackThread() {
        val recorder = Recorder()
        w.account.setObserver(recorder)
        waitUntil("the current state and room list") { recorder.states.isNotEmpty() && recorder.lists.isNotEmpty() }
        val test = Thread.currentThread().name
        assertTrue("$test / ${recorder.threads}", recorder.threads.none { it == test })
        assertEquals(w.account.state(), recorder.states.last())
        // JNA attaches the facade's thread to the JVM for each callback under a generated
        // name ("Thread-<n>", a new one per call), so the name notify.rs gives the thread is
        // only visible as the native one (pthread_getname_np, Linux and macOS).
        w.account.setObserver(null)
        assumeTrue(
            "pthread_getname_np is not available on ${System.getProperty("os.name")}: the native thread name is not checked",
            nativeThreadNamesSupported,
        )
        assertTrue("${recorder.nativeThreads}", recorder.nativeThreads.all { it == "rustket-cb" })
    }

    @Test
    fun flowsShowTheLoginFormAndAWrongPassword() = runBlocking<Unit> {
        AccountFlows(w.account).use { flows ->
            val form = flows.state.await("the login form") {
                it.phase is AccountPhase.SignedOut && it.login?.options?.form == true
            }
            assertEquals(w.account.serverId(), form.serverId)
            assertNull(form.me)
            assertEquals(RestStub.SITE_NAME, form.login?.siteName)

            wrongPassword()
            val e = expectThrows<FfiException.Unauthorized>("a wrong password") {
                w.account.loginPassword("alice", "wrong")
            }
            assertEquals(AuthRejection.INVALID_CREDENTIALS, e.rejection)
            // Back to the form: the flow ends on the state the call left.
            val after = w.account.state()
            val shown = flows.state.await("the state after the failed login") { it.revision >= after.revision }
            assertEquals(after, shown)
            assertTrue(shown.phase is AccountPhase.SignedOut)
            assertFalse(checkNotNull(shown.login).busy)
            assertNull(checkNotNull(shown.login).twoFactor)
            assertNotEquals(form.revision, shown.revision)
            assertEquals(1, w.stub.requestsTo("POST", "/api/v1/login").size)
        }
    }

    @Test
    fun noticeRaisedBeforeCollectionIsReceivedLater() = runBlocking<Unit> {
        AccountFlows(w.account).use { flows ->
            flows.state.await("the login form") { it.login?.options != null }
            // A login whose caller stops waiting while the server holds the request: its
            // outcome then exists only as a notice (LoginFailed), raised while nobody collects.
            val answer = CountDownLatch(1)
            w.stub.route("POST", "/api/v1/login") {
                answer.await(WAIT_MS, TimeUnit.MILLISECONDS)
                RestStub.Reply.fixture(401, "login_unauthorized.json")
            }
            val caller = launch(Dispatchers.Default) { w.account.loginPassword("alice", "wrong") }
            w.stub.awaitRequest("POST", "/api/v1/login")
            caller.cancelAndJoin()
            // Read while the stub still holds the request: nothing can settle before it answers.
            val busy = w.account.state().revision
            answer.countDown()
            flows.state.await("the login settled") { it.revision > busy && it.login?.busy == false }
            // Barrier: the facade publishes the settled state before it raises the notice, so a
            // collector started now could still be subscribed in time. The actor handles the
            // filter only after the login's result (its notice included), and the room list it
            // publishes reaches the adapter after the notice on the one callback thread (a
            // failed login on a signed-out account publishes no room list before it). Once
            // the flow shows the filter, the notice was raised with nobody collecting.
            val filter = "barrier-${UUID.randomUUID()}"
            w.account.setRoomFilter(filter)
            flows.roomList.await("the room list with the barrier filter") { it.filter == filter }

            val notice = withTimeoutOrNull(WAIT_MS) { flows.notices.first() }
            assertEquals(
                AccountNotice.LoginFailed(
                    ErrorInfo(ErrorKind.Unauthorized(AuthRejection.INVALID_CREDENTIALS), null),
                ),
                notice,
            )
        }
    }

    @Test
    fun throwingObserverIsLoggedAndKeepsGettingStates() = runBlocking<Unit> {
        TestLogSink.install()
        val marker = "observer test failure ${UUID.randomUUID()}"
        val calls = CopyOnWriteArrayList<AccountSnapshot>()
        w.account.setObserver(object : Recorder() {
            override fun onState(state: AccountSnapshot) {
                calls += state
                throw IllegalStateException(marker)
            }
        })
        waitUntil("the first state") { calls.isNotEmpty() }
        // Later snapshots still arrive: a failed login publishes busy, then the form again.
        wrongPassword()
        expectThrows<FfiException.Unauthorized>("a wrong password") { w.account.loginPassword("alice", "wrong") }
        val last = w.account.state().revision
        assertTrue("the failed login published a new state", last > calls.first().revision)
        waitUntil("the state after the failed login") { calls.any { it.revision >= last } }
        waitUntil("the log line of the failed callback") {
            TestLogSink.events.any { it.message.contains(marker) }
        }
        val event = TestLogSink.events.first { it.message.contains(marker) }
        assertEquals(LogLevel.DEBUG, event.level)
        assertTrue(event.message, event.message.contains("on_state"))
        w.account.setObserver(null)
    }

    @Test
    fun removedObserverGetsNothing() = runBlocking<Unit> {
        val removed = Recorder()
        w.account.setObserver(removed)
        waitUntil("the first state") { removed.states.isNotEmpty() }
        w.account.setObserver(null)
        // A callback already being delivered at the removal may still complete (documented);
        // it carries a revision up to this one.
        val removedAt = w.account.state().revision

        // A change after the removal: a failed login publishes new states.
        wrongPassword()
        expectThrows<FfiException.Unauthorized>("a wrong password") { w.account.loginPassword("alice", "wrong") }
        val last = w.account.state().revision
        assertTrue("the failed login published a new state", last > removedAt)

        // Barrier: callbacks of all accounts of a Rustket run in order on its one callback
        // thread. A second account's observer set now gets its state only after every
        // delivery the login queued has run, to whichever observer the account had.
        RestStub().use { other ->
            val witness = Recorder()
            val second = w.rustket.probeServer(other.url).use { w.rustket.addServer(it) }
            second.setObserver(witness)
            waitUntil("the second account's state") { witness.states.isNotEmpty() }
            second.setObserver(null)
            w.rustket.removeServer(second.serverId())
            second.close()
        }
        assertTrue(
            "the removed observer got ${removed.states.map { it.revision }} after revision $removedAt",
            removed.states.none { it.revision > removedAt },
        )
        // An observer set later does see the change.
        val sentinel = Recorder()
        w.account.setObserver(sentinel)
        waitUntil("the sentinel's state") { sentinel.states.any { it.revision >= last } }
        w.account.setObserver(null)
    }

    @Test
    fun replacingTheObserverFromItsCallbackDoesNotDeadlock() {
        val next = Recorder()
        val replaced = AtomicBoolean(false)
        w.account.setObserver(object : Recorder() {
            override fun onState(state: AccountSnapshot) {
                super.onState(state)
                if (replaced.compareAndSet(false, true)) w.account.setObserver(next)
            }
        })
        waitUntil("the replacing observer's state reaching the next one") { next.states.isNotEmpty() }
        assertTrue(replaced.get())
        // The account still answers.
        assertEquals(w.account.state().serverId, next.states.last().serverId)
        w.account.setObserver(null)
    }
}
