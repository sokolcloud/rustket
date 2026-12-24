package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.AccountConfirmation
import io.github.sokolcloud.rustket.ffi.AuthRejection
import io.github.sokolcloud.rustket.ffi.BrowserCompletion
import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.LinkOutcome
import io.github.sokolcloud.rustket.ffi.LoginOutcome
import io.github.sokolcloud.rustket.ffi.TwoFactorMethod
import io.github.sokolcloud.rustket.ffi.TwoFactorPrompt
import io.github.sokolcloud.rustket.ffi.TextValue
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** Every LinkOutcome to its route, and the link gate across a recreated activity. */
class LinkRouterTest {
    private val confirmation = AccountConfirmation(9u, "s2", "bob", "Bob", null)
    private val prompt = TwoFactorPrompt(TwoFactorMethod.EMAIL, listOf(TwoFactorMethod.EMAIL), "bob", true, null)

    private fun route(outcome: LinkOutcome) = LinkRouter.route(outcome) { id -> "https://$id.example.com" }

    @Test
    fun loginOutcomesShowTheirAccount() {
        assertEquals(LinkRoute(select = "s1"), route(LinkOutcome.Login("s1", LoginOutcome.SignedIn)))
        assertEquals(LinkRoute(select = "s1"), route(LinkOutcome.Login("s1", LoginOutcome.TwoFactorRequired(prompt))))
        assertEquals(LinkRoute(select = "s1"), route(LinkOutcome.Login("s1", LoginOutcome.ConfirmAccount(confirmation))))
        // The confirmation's dialog comes from the account's state; the route only selects it.
        assertEquals(LinkRoute(select = "s2"), route(LinkOutcome.ConfirmAccount(confirmation)))
    }

    @Test
    fun aSecondLinkOrAnAuthErrorIsTold() {
        val cancelled = route(LinkOutcome.LoginCancelled("s1"))
        assertEquals("s1", cancelled.select)
        assertEquals("deeplink.duplicate_token", cancelled.message?.key)

        val error = route(LinkOutcome.AuthError("s1", "access_denied"))
        assertEquals("s1", error.select)
        assertEquals("mobile.link.auth_error", error.message?.key)
        assertEquals(TextValue.Text("access_denied"), error.message?.args?.single()?.value)
        assertResolvable(cancelled.message!!)
        assertResolvable(error.message!!)
    }

    @Test
    fun aRoomLinkSelectsTheAccountAndIsKept() {
        val r = route(LinkOutcome.OpenRoom("s1", "R1", "channel/general", null))
        assertEquals("s1", r.select)
        assertEquals(RoomRequest("s1", "R1", "channel/general"), r.room)
        // The room itself opens once the list has it; nothing to tell before.
        assertNull(r.message)
    }

    @Test
    fun aRoomLinksMessageGoesWithItsRequest() {
        val r = route(LinkOutcome.OpenRoom("s1", "R1", null, "M1"))
        assertEquals(RoomRequest("s1", "R1", null, messageId = "M1"), r.room)
        // Never the link's values in a log line.
        assertFalse(r.room.toString().contains("M1") || r.room.toString().contains("R1"))
    }

    @Test
    fun anUnknownServerOpensAddServerFilledIn() {
        assertEquals(LinkRoute(addServer = "https://chat.example.com"), route(LinkOutcome.OfferAddServer("https://chat.example.com")))
    }

    @Test
    fun anotherOriginOnlyWarns() {
        val r = route(LinkOutcome.OtherOrigin("s1", "http://s1.example.com:8080"))
        assertNull(r.select)
        assertNull(r.addServer)
        val warning = r.warning!!
        assertEquals("deeplink.other_origin_title", warning.title.key)
        assertEquals(
            mapOf("link" to "http://s1.example.com:8080", "server" to "https://s1.example.com"),
            warning.body.args.associate { it.name to (it.value as TextValue.Text).value },
        )
        assertResolvable(warning.title)
        assertResolvable(warning.body)
    }

    @Test
    fun invitesAreRefusedAndIgnoredLinksDoNothing() {
        assertEquals("app.url_refused", route(LinkOutcome.Unsupported).message?.key)
        assertEquals(LinkRoute.NOTHING, route(LinkOutcome.Ignored))
    }

    @Test
    fun aLinkRefusedForGoodEndsThePendingBrowserLogin() {
        val refused = ErrorInfo(ErrorKind.Unauthorized(AuthRejection.INVALID_CREDENTIALS), null)
        val r = LinkRouter.failed(refused, listOf("s1"))
        assertEquals("s1", r.cancelLogin)
        assertEquals("s1", r.select)
        assertEquals("mobile.link.browser_login_failed", r.message?.key)
        assertResolvable(r.message!!)
        // Which login it was is not clear: none is cancelled, the user is still told.
        val two = LinkRouter.failed(refused, listOf("s1", "s2"))
        assertNull(two.cancelLogin)
        assertEquals("mobile.link.browser_login_failed", two.message?.key)
        assertNull(LinkRouter.failed(refused, emptyList()).cancelLogin)
        assertEquals("s1", LinkRouter.failed(ErrorInfo(ErrorKind.NotRocketChat, null), listOf("s1")).cancelLogin)
    }

    /** Two logins were pending and the core ended the link's own: the other one goes on. */
    @Test
    fun aRefusedLinkDoesNotEndTheLoginOfAnotherAccount() {
        val refused = ErrorInfo(ErrorKind.Unauthorized(AuthRejection.INVALID_CREDENTIALS), null)
        val r = LinkRouter.failed(refused, before = listOf("s1", "s2"), after = listOf("s2"))
        assertNull(r.cancelLogin)
        assertNull(r.select)
        assertEquals("mobile.link.browser_login_failed", r.message?.key)
        // One that began while the link was looked at is not the link's either.
        assertNull(LinkRouter.failed(refused, before = emptyList(), after = listOf("s2")).cancelLogin)
        assertNull(LinkRouter.failed(refused, before = listOf("s1"), after = listOf("s2")).cancelLogin)
        assertEquals("s1", LinkRouter.failed(refused, before = listOf("s1"), after = listOf("s1", "s2")).cancelLogin)
    }

    @Test
    fun aLinkThatFailedForNowLeavesTheLoginPending() {
        for (kind in listOf(ErrorKind.Network, ErrorKind.Timeout, ErrorKind.Server, ErrorKind.RateLimited(1_000u))) {
            val r = LinkRouter.failed(ErrorInfo(kind, null), listOf("s1"))
            assertNull(kind.toString(), r.cancelLogin)
            assertEquals(ErrorText.of(ErrorInfo(kind, null)), r.message)
        }
        assertEquals(LinkRoute.NOTHING, LinkRouter.failed(ErrorInfo(ErrorKind.Cancelled, null), listOf("s1")))
    }

    @Test
    fun aQueuedBrowserUrlOpensOnlyWhileItsLoginIsPending() {
        val pending = BrowserPending("https://chat.example.com/login", null, false, 3u)
        assertTrue(BrowserRules.stillOpens(pending, pending.url, 3u, BrowserCompletion.DEEP_LINK))
        // The login ended (cancelled, expired, signed in): the state no longer shows it.
        assertFalse(BrowserRules.stillOpens(pending, pending.url, 3u, null))
        assertFalse(BrowserRules.stillOpens(pending, pending.url, 4u, null))
        // Replaced by a newer login, or none of ours.
        assertFalse(BrowserRules.stillOpens(pending, "https://chat.example.com/older", 3u, BrowserCompletion.DEEP_LINK))
        assertFalse(BrowserRules.stillOpens(null, pending.url, 3u, BrowserCompletion.DEEP_LINK))
    }

    @Test
    fun aStateOlderThanTheLoginDoesNotStopItsUrl() {
        // begin_browser_login answered at revision 3; the app still holds the state of
        // revision 2, from before the login, which shows no browser login.
        val pending = BrowserPending("https://chat.example.com/login", null, false, 3u)
        assertTrue(BrowserRules.stillOpens(pending, pending.url, 2u, null))
        assertTrue(BrowserRules.stillPending(pending, 2u, null))
        assertFalse(BrowserRules.stillPending(pending, 3u, null))
    }

    @Test
    fun loginProgressNoticesShowTheirAccount() {
        assertEquals(LinkRoute(select = "s1"), LinkRouter.progress("s1", LoginOutcome.SignedIn))
        assertEquals(LinkRoute(select = "s1"), LinkRouter.progress("s1", LoginOutcome.TwoFactorRequired(prompt)))
        assertEquals(LinkRoute(select = "s2"), LinkRouter.progress("s1", LoginOutcome.ConfirmAccount(confirmation)))
    }

    private val view = LinkGate.ACTION_VIEW
    private val link = "rocketchat://auth?host=chat.example.com"

    private fun gate(
        action: String? = view,
        scheme: String? = "rocketchat",
        data: String? = link,
        flags: Int = 0,
        handled: Boolean = false,
        restored: Boolean = false,
    ) = LinkGate.linkToHandle(action, scheme, data, flags, handled, restored)

    @Test
    fun aLinkIsHandledOnceAcrossARecreatedActivity() {
        // First delivery (onCreate without saved state, or onNewIntent).
        assertEquals(link, gate())
        // The same intent after a rotation or a restore: the activity has a saved state.
        assertNull(gate(restored = true))
        // The activity's own intent, replaced by a marked copy after handling.
        assertNull(gate(handled = true))
        // Started again from the recent-apps list, the system repeats the original intent.
        assertNull(gate(flags = LinkGate.FLAG_FROM_HISTORY))
    }

    @Test
    fun onlyRocketChatViewIntentsCarryLinks() {
        assertEquals(link, gate(scheme = "RocketChat"))
        assertNull(gate(action = "android.intent.action.MAIN"))
        assertNull(gate(action = null))
        assertNull(gate(scheme = "https", data = "https://chat.example.com"))
        assertNull(gate(scheme = null))
        assertNull(gate(data = null))
        assertNull(gate(data = ""))
    }

    @Test
    fun anAuthTabGivesItsLinkOnlyWhenTheLoginCameBack() {
        assertEquals(link, LinkGate.linkOfTab(finished = true, scheme = "rocketchat", data = link))
        assertEquals(link, LinkGate.linkOfTab(finished = true, scheme = "RocketChat", data = link))
        // Closed by the user, or an answer that is no link of ours.
        assertNull(LinkGate.linkOfTab(finished = false, scheme = "rocketchat", data = link))
        assertNull(LinkGate.linkOfTab(finished = false, scheme = null, data = null))
        assertNull(LinkGate.linkOfTab(finished = true, scheme = null, data = null))
        assertNull(LinkGate.linkOfTab(finished = true, scheme = "https", data = "https://chat.example.com"))
        assertNull(LinkGate.linkOfTab(finished = true, scheme = "rocketchat", data = ""))
    }

    @Test
    fun aBrowserLoginOpensOnlyWebPages() {
        for (scheme in listOf("https", "http", "HTTPS")) assertTrue(scheme, LinkGate.isPage(scheme))
        for (scheme in listOf("file", "content", "intent", "tel", "mailto", "rocketchat", "", null)) assertFalse("$scheme", LinkGate.isPage(scheme))
    }
}
