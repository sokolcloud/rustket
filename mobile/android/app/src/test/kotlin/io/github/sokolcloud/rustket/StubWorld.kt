package io.github.sokolcloud.rustket

import io.github.sokolcloud.rustket.ffi.Account
import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.LoginOutcome
import io.github.sokolcloud.rustket.ffi.Rustket
import java.util.concurrent.ConcurrentLinkedQueue
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals

/**
 * A started [Rustket] with one account on a [RestStub], for the tests against the stub.
 * `POST /api/v1/login` answers the next reply of [logins], then `login_success.json`;
 * `POST /api/v1/logout` answers success. Close it (the `Rustket` first, then the stub).
 */
class StubWorld : AutoCloseable {
    val stub = RestStub()
    val logins = ConcurrentLinkedQueue<RestStub.Reply>()
    val rustket: Rustket = Rustket.withMemorySecrets(HostLibrary.tempDirs())
    val account: Account

    init {
        stub.route("POST", "/api/v1/login") { logins.poll() ?: RestStub.Reply.fixture(200, "login_success.json") }
        stub.route(
            "POST",
            "/api/v1/logout",
            RestStub.Reply.json(200, """{"status":"success","data":{"message":"You've been logged out!"}}"""),
        )
        try {
            account = runBlocking {
                rustket.start()
                rustket.probeServer(stub.url).use { rustket.addServer(it) }
            }
        } catch (e: Throwable) {
            close()
            throw e
        }
    }

    /** Signs in with the stub's `login_success.json` (user alice). */
    suspend fun signIn() {
        assertEquals(LoginOutcome.SignedIn, account.loginPassword("alice", "alicepass"))
        assertEquals(AccountPhase.SignedIn, account.state().phase)
    }

    override fun close() {
        try {
            rustket.close()
        } finally {
            stub.close()
        }
    }

    companion object {
        /** The user of `login_success.json`. */
        const val UID = "Er3h8XYKahaopbSA7"

        /** The token of `login_success.json` (a fixture value, not a real secret). */
        const val TOKEN = "C5uOer_1-xJf6DBAgdPSOWfFWJPFL76k7wC_qx64k42"
    }
}
