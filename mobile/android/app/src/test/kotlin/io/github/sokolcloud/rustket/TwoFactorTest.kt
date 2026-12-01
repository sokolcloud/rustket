package io.github.sokolcloud.rustket

import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LoginOutcome
import io.github.sokolcloud.rustket.ffi.TwoFactorMethod
import java.time.Instant
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

/** An e-mail two-factor round against the stub: enums with data and nested records cross intact. */
class TwoFactorTest {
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

    @Test
    fun emailRoundWrongCodeAndCancel() = runBlocking<Unit> {
        AccountFlows(w.account).use { flows ->
            flows.state.await("the login form") { it.login?.options != null }
            w.logins += RestStub.Reply.fixture(401, "login_totp_required_email.json")
            val outcome = w.account.loginPassword("carol", "carolpass")
            val prompt = (outcome as? LoginOutcome.TwoFactorRequired)?.prompt
                ?: throw AssertionError("no two-factor prompt: $outcome")
            // login_totp_required_email.json
            assertEquals(TwoFactorMethod.EMAIL, prompt.method)
            assertEquals(listOf(TwoFactorMethod.EMAIL), prompt.available)
            assertEquals("carol", prompt.emailOrUsername)
            assertFalse(prompt.codeSent)
            assertEquals(Instant.parse("2026-11-07T17:05:23.370Z").toEpochMilli(), prompt.expiresAtMs)
            assertEquals(prompt, w.account.state().login?.twoFactor)
            flows.state.await("the prompt in the flow") { it.login?.twoFactor == prompt }

            w.logins += RestStub.Reply.json(
                401,
                """{"success":false,"error":"totp-invalid","status":"error",""" +
                    """"details":{"method":"email"},"message":"TOTP Invalid"}""",
            )
            expectThrows<FfiException.TwoFactorInvalid>("a wrong code") { w.account.submitTwoFactorCode("111111") }
            val kept = checkNotNull(w.account.state().login)
            assertEquals(prompt, kept.twoFactor)
            assertFalse(kept.busy)
            val requests = w.stub.requestsTo("POST", "/api/v1/login")
            assertEquals(2, requests.size)
            assertTrue("the code was sent", requests[1].body.contains("111111"))

            w.account.cancelLogin()
            val back = flows.state.await("the form after cancelLogin") {
                val login = it.login
                login != null && login.twoFactor == null
            }
            assertTrue(back.phase is AccountPhase.SignedOut)
            assertNull(back.me)
            expectThrows<FfiException.NoLoginInProgress>("a code after cancelLogin") {
                w.account.submitTwoFactorCode("222222")
            }
            assertEquals(2, w.stub.requestsTo("POST", "/api/v1/login").size)
        }
    }
}
