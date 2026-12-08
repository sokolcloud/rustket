package io.github.sokolcloud.rustket

import io.github.sokolcloud.rustket.ffi.Account
import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.AccountSnapshot
import io.github.sokolcloud.rustket.ffi.Connection
import io.github.sokolcloud.rustket.ffi.Delivery
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LoginOutcome
import io.github.sokolcloud.rustket.ffi.RoomClosedReason
import io.github.sokolcloud.rustket.ffi.RoomListSnapshot
import io.github.sokolcloud.rustket.ffi.Rustket
import io.github.sokolcloud.rustket.ffi.SendOptions
import io.github.sokolcloud.rustket.ffi.TimelineSnapshot
import java.net.URI
import java.util.UUID
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

/**
 * The path a user walks, through the bindings and the flow adapters, against the live dev
 * server (opt-in: `-Prustket.liveServer=http://localhost:3000`; never a production server).
 * Uses the seeded users alice and bob; makes its own uniquely named private room over REST
 * and deletes it in a `finally`. Also the room cases that need a connected session and so
 * cannot run against the REST stub: open, first page, detach, close, `use {}`, `onClosed`.
 */
class LiveFlowTest {
    private lateinit var server: String

    @Before
    fun needsLiveServer() {
        server = HostLibrary.assumeLiveServer()
        HostLibrary.assume()
        HostLibrary.assumeNoProxyFor(checkNotNull(URI(server).host))
    }

    private fun rows(list: RoomListSnapshot) = list.sections.flatMap { it.rooms }

    private suspend fun StateFlow<TimelineSnapshot?>.awaitTimeline(
        what: String,
        predicate: (TimelineSnapshot) -> Boolean,
    ): TimelineSnapshot = checkNotNull(await(what, LIVE_WAIT_MS) { it != null && predicate(it) })

    private suspend fun signedInAndOnline(
        flows: AccountFlows,
        what: String,
        also: (AccountSnapshot) -> Boolean,
    ) = flows.state.await(what, LIVE_WAIT_MS) {
        it.phase == AccountPhase.SignedIn && it.connection == Connection.Online && also(it)
    }

    @Test
    fun aliceWalksThroughTheApp() = runBlocking<Unit> {
        val rest = LiveRest(server)
        val prefix = "s7k-live-${System.currentTimeMillis()}-${UUID.randomUUID().toString().take(8)}"
        var alice: LiveRest.Login? = null
        var bob: LiveRest.Login? = null
        var rid: String? = null
        val cleanup = Cleanup()
        try {
            alice = rest.login("alice", "alicepass")
            bob = rest.login("bob", "bobpass")
            val aliceRest = checkNotNull(alice)
            val bobRest = checkNotNull(bob)
            Rustket.withMemorySecrets(HostLibrary.tempDirs()).use { rustket ->
                rustket.start()
                val account = rustket.probeServer(server).use { rustket.addServer(it) }
                try {
                    AccountFlows(account).use { flows ->
                        flows.state.await("the login form", LIVE_WAIT_MS) { it.login?.options?.form == true }
                        assertEquals(LoginOutcome.SignedIn, account.loginPassword("alice", "alicepass"))
                        val online = signedInAndOnline(flows, "alice online") { true }
                        assertEquals("alice", online.me?.username)
                        val general = flows.roomList.await("general in the room list", LIVE_WAIT_MS) { list ->
                            rows(list).any { it.name == "general" }
                        }.let { list -> rows(list).first { it.name == "general" } }

                        val room = rest.createGroup(aliceRest, "$prefix-room", listOf("bob"))
                        rid = room
                        flows.roomList.await("the new room in the list", LIVE_WAIT_MS) { list ->
                            rows(list).any { it.rid == room }
                        }

                        val usedFlows = roomWalk(account, room, prefix, rest, bobRest)
                        val detachedFlows = detachedRoom(account, room)

                        rustket.suspend()
                        val suspended = flows.state.await("Suspended in the flow", LIVE_WAIT_MS) {
                            it.phase == AccountPhase.Suspended
                        }
                        assertEquals(Connection.Offline, suspended.connection)
                        rustket.resume()
                        signedInAndOnline(flows, "online again after resume") { it.revision > suspended.revision }
                        // Barrier: callbacks run in order on one thread, and the rooms' Close
                        // came before Suspend. An onClosed of the rooms ended by `use {}` and
                        // `detach()` would have arrived before these states.
                        assertNull(usedFlows.closedReason.value)
                        assertNull(detachedFlows.closedReason.value)

                        // The facade ends a room that leaves the account: Gone.
                        val goneFlows = RoomFlows()
                        account.openRoom(room, goneFlows).use {
                            goneFlows.timeline.awaitTimeline("the room before it is deleted") { true }
                            rest.deleteGroup(aliceRest, room)
                            rid = null
                            assertEquals(
                                RoomClosedReason.GONE,
                                goneFlows.closedReason.await("onClosed(Gone)", LIVE_WAIT_MS) { it != null },
                            )
                        }

                        // A room open when the account signs out: SignedOut.
                        val openFlows = RoomFlows()
                        account.openRoom(general.rid, openFlows).use {
                            openFlows.timeline.awaitTimeline("general's timeline") { true }
                            account.logout(false)
                            assertEquals(
                                RoomClosedReason.SIGNED_OUT,
                                openFlows.closedReason.await("onClosed(SignedOut)", LIVE_WAIT_MS) { it != null },
                            )
                        }
                        assertEquals(AccountPhase.SignedOut(null), account.state().phase)
                    }
                    rustket.removeServer(account.serverId())
                    assertEquals(emptyList<Any>(), rustket.accounts())
                } finally {
                    // A failure half way: end the facade's own session too, so that no token of
                    // this test stays valid on the shared server.
                    if (account.info().signedIn) cleanup.run("the facade's sign-out") { account.logout(false) }
                    account.close()
                }
            }
        } catch (e: Throwable) {
            cleanup.primary = e
            throw e
        } finally {
            rid?.let { r -> cleanup.run("deleting the room $prefix-room") { rest.deleteGroup(checkNotNull(alice), r) } }
            alice?.let { cleanup.run("the REST sign-out of alice") { rest.logout(it) } }
            bob?.let { cleanup.run("the REST sign-out of bob") { rest.logout(it) } }
            cleanup.finish()
        }
    }

    /**
     * Clean-up steps that must all run: a failed step is added as suppressed to the test's
     * failure, or thrown at the end when the test itself passed. Only the step and the
     * exception's class are named (a REST call may have carried a token).
     */
    private class Cleanup {
        var primary: Throwable? = null
        private val failures = mutableListOf<Throwable>()

        suspend fun run(what: String, block: suspend () -> Unit) {
            try {
                block()
            } catch (e: Throwable) {
                failures += AssertionError("clean-up failed: $what (${e.javaClass.name})")
            }
        }

        fun finish() {
            val first = failures.firstOrNull() ?: return
            val target = primary
            if (target != null) {
                failures.forEach(target::addSuppressed)
            } else {
                failures.drop(1).forEach(first::addSuppressed)
                throw first
            }
        }
    }

    /** Open, first page, send, a message from bob, older pages, read; closed with `use {}`. */
    private suspend fun roomWalk(
        account: Account,
        rid: String,
        prefix: String,
        rest: LiveRest,
        bob: LiveRest.Login,
    ): RoomFlows {
        val flows = RoomFlows()
        val room = account.openRoom(rid, flows)
        room.use {
            assertEquals(rid, room.rid())
            val first = flows.timeline.awaitTimeline("the first page") { it.firstPageLoaded && !it.loadingBefore }
            assertEquals(rid, first.rid)

            val text = "$prefix hello from alice"
            val id = room.send(text, SendOptions())
            // Published before send returned, under its final id.
            assertTrue(room.snapshot().rows.any { it.id == id })
            val sent = flows.timeline.awaitTimeline("the message as sent") { t ->
                t.rows.any { it.id == id && it.delivery == Delivery.Sent }
            }
            assertTrue(sent.rows.first { it.id == id }.author.isMe)

            val bobId = rest.postMessage(bob, rid, "$prefix hello from bob")
            val withBob = flows.timeline.awaitTimeline("bob's message") { t -> t.rows.any { it.id == bobId } }
            assertEquals("bob", withBob.rows.first { it.id == bobId }.author.username)

            // The room is new: the first page held everything.
            assertFalse(room.loadOlder())
            room.markRead(false)
            assertNull(flows.closedReason.value)
        }
        // use {} released the object: the bindings refuse further calls.
        expectThrows<IllegalStateException>("a call on a closed Room") { room.rid() }
        room.close()
        // No onClosed: checked again after a barrier by the caller.
        return flows
    }

    /** detach(): later calls answer UnknownRoom; close() twice is harmless. */
    private suspend fun detachedRoom(account: Account, rid: String): RoomFlows {
        val flows = RoomFlows()
        val room = account.openRoom(rid, flows)
        flows.timeline.awaitTimeline("the timeline") { true }
        room.detach()
        room.detach()
        expectThrows<FfiException.UnknownRoom>("loadOlder after detach") { room.loadOlder() }
        expectThrows<FfiException.UnknownRoom>("send after detach") { room.send("not sent", SendOptions()) }
        expectThrows<FfiException.UnknownRoom>("markRead after detach") { room.markRead(false) }
        assertEquals(rid, room.snapshot().rid)
        room.close()
        room.close()
        // No onClosed: checked again after a barrier by the caller.
        return flows
    }

    companion object {
        /** The live server answers within this. */
        const val LIVE_WAIT_MS = 30_000L
    }
}
