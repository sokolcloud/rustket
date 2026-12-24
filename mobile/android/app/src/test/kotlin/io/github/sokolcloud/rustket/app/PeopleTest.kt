package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.Author
import io.github.sokolcloud.rustket.ffi.BlockAction
import io.github.sokolcloud.rustket.ffi.Blocking
import io.github.sokolcloud.rustket.ffi.DirectoryRowKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.MemberActions
import io.github.sokolcloud.rustket.ffi.MemberRow
import io.github.sokolcloud.rustket.ffi.MembersPage
import io.github.sokolcloud.rustket.ffi.MembersQuery
import io.github.sokolcloud.rustket.ffi.PresenceStatus
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.UserCard
import io.github.sokolcloud.rustket.ffi.UserRef
import io.github.sokolcloud.rustket.waitUntil
import java.util.Locale
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CopyOnWriteArrayList
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.cancel
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

fun memberRow(id: String, roles: List<String> = emptyList(), status: PresenceStatus = PresenceStatus.ONLINE) =
    MemberRow(id, "user-$id", "Name $id", "https://chat.example.com/avatar/user-$id", status, roles)

fun userCard(
    userId: String = "u-bob",
    username: String = "bob",
    name: String = "Bob",
    roles: List<String> = emptyList(),
    roomRoles: List<String>? = null,
    bio: String? = null,
    utcOffsetMin: Int? = null,
    isMe: Boolean = false,
    directRid: String? = null,
    canMessage: Boolean = true,
    statusText: String? = null,
    member: MemberActions? = null,
    block: BlockAction = BlockAction.NOT_OFFERED,
    canReport: Boolean = !isMe,
    blocking: Blocking = Blocking(BlockAction.NOT_OFFERED, ignores = false),
) = UserCard(
    userId, username, name, "https://chat.example.com/avatar/$username", PresenceStatus.AWAY, statusText, roles, roomRoles, bio,
    utcOffsetMin, member, isMe, directRid, canMessage, block, canReport, blocking,
)

/**
 * The people of a room: a user's card (its states, its action, its roles, the local time from the
 * offset), where a card is asked from and how, and the members' list (the query it is asked with,
 * an older answer ignored, the filter, paging once per reach, the total, `NotAllowed`, a pull).
 */
class PeopleTest {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val asked = CopyOnWriteArrayList<String>()
    private val gates = ConcurrentHashMap<String, CompletableDeferred<Unit>>()
    private val cancelled = CopyOnWriteArrayList<String>()

    @After
    fun stop() = scope.cancel()

    private fun child() = CoroutineScope(scope.coroutineContext + SupervisorJob(scope.coroutineContext[Job]))

    // The local time

    @Test
    fun theLocalTimeComesFromTheOffsetAlsoWithMinutesAndAcrossTheDay() {
        // 2026-12-16 10:20:30 UTC.
        val now = 1_797_416_430_000L
        assertEquals(10 * 60 + 20, CardRules.minuteOfDay(now, 0))
        assertEquals("10:20", CardRules.localTime(now, 0))
        assertEquals("15:50", CardRules.localTime(now, 5 * 60 + 30))
        assertEquals("06:50", CardRules.localTime(now, -(3 * 60 + 30)))
        assertEquals("16:05", CardRules.localTime(now, 5 * 60 + 45))
        // Over midnight forwards and backwards.
        assertEquals("00:20", CardRules.localTime(now, 14 * 60))
        assertEquals("20:20", CardRules.localTime(now, -14 * 60))
        val nearMidnight = now + (13 * 60 + 30) * 60_000L // 23:50 UTC
        assertEquals("05:20", CardRules.localTime(nearMidnight, 5 * 60 + 30))
        assertEquals("20:20", CardRules.localTime(nearMidnight, -(3 * 60 + 30)))
        // A time before 1970 is still a time of the day.
        assertEquals("23:59", CardRules.localTime(-60_000L, 0))
        // No offset: no local time.
        assertNull(CardRules.localTime(now, null))
        // A device on 12 hours.
        assertEquals("3:50 PM", CardRules.localTime(now, 5 * 60 + 30, h24 = false, locale = Locale.US))
        assertEquals("12:20 AM", CardRules.localTime(now, 14 * 60, h24 = false, locale = Locale.US))
        assertEquals("12:05 PM", CardRules.clock(12 * 60 + 5, h24 = false, locale = Locale.US))
    }

    @Test
    fun theClockMovesAtTheNextMinute() {
        assertEquals(29_500L, CardRules.untilNextMinute(1_797_416_430_500L))
        assertEquals(60_000L, CardRules.untilNextMinute(1_797_416_400_000L))
        assertEquals(1L, CardRules.untilNextMinute(1_797_416_459_999L))
        assertEquals(60_000L, CardRules.untilNextMinute(-60_000L))
    }

    // What a card shows and does

    @Test
    fun messageOpensTheDirectRoomOrAsksByUserNameAndNeverOnOnesOwnCard() {
        assertEquals(CardAction.Room("dm-1"), CardRules.action(userCard(directRid = "dm-1")))
        assertEquals(CardAction.User("bob"), CardRules.action(userCard(directRid = null)))
        assertEquals(CardAction.User("bob"), CardRules.action(userCard(directRid = "")))
        assertNull(CardRules.action(userCard(isMe = true, directRid = "dm-1")))
        assertNull(CardRules.action(userCard(canMessage = false, directRid = "dm-1")))
        assertNull(CardRules.action(userCard(canMessage = true, username = "")))
    }

    @Test
    fun theRoomsRolesComeFirstEachOnceAndUnknownRolesShowTheirId() {
        val chips = CardRules.roles(userCard(roles = listOf("admin", "owner", "Support"), roomRoles = listOf("owner", "moderator")))
        assertEquals(listOf("owner", "moderator", "admin", "Support"), chips.map { it.id })
        assertEquals(text("room_panel.role_owner"), chips[0].label)
        assertEquals(text("room_panel.role_admin"), chips[2].label)
        assertNull(chips[3].label)
        assertEquals(listOf("leader"), RoleRules.chips(listOf("leader", " ")).map { it.id })
        assertTrue(CardRules.roles(userCard()).isEmpty())
    }

    // Where a card is asked from

    @Test
    fun aCardIsAskedByIdFromRowsAndAuthorsAndByUserNameFromMentionsAndPartners() {
        assertEquals(UserRef.Id("u-7"), CardRules.ofMember(memberRow("u-7")))
        assertEquals(UserRef.Id("u-bob"), CardRules.ofAuthor(Author("u-bob", "bo…", "Bob", null, false)))
        assertNull(CardRules.ofAuthor(Author("", "bob", "Bob", null, false)))
        assertEquals(UserRef.Username("carol"), CardRules.ofMention(AppTarget.User("carol")))
        assertNull(CardRules.ofMention(AppTarget.Name("general")))
        assertNull(CardRules.ofMention(AppTarget.Room("R")))
        assertEquals(UserRef.Username("dave"), CardRules.ofPartner("dave"))
        assertEquals(UserRef.Id("u-e"), CardRules.ofDirectory(dirRow("u-e", DirectoryRowKind.User, username = "eve")))
        assertNull(CardRules.ofDirectory(dirRow("r-1", DirectoryRowKind.Channel(false))))
        // A person found by the room list's search (a long press), by id.
        val found = FindRules.person(foundPerson("fay"))
        assertEquals(UserRef.Id("id-fay"), CardRules.ofFound(found))
        assertNull(CardRules.ofFound(found.copy(userId = "")))
    }

    // The card's states

    private fun card(who: UserRef = UserRef.Id("u-bob"), answer: suspend (UserRef, String?) -> UserCard) =
        UserCardModel("s", who, "R", child(), { w, r ->
            asked += "${if (w is UserRef.Id) w.userId else (w as UserRef.Username).username}|${r ?: "-"}"
            answer(w, r)
        }, {})

    @Test
    fun aCardIsLoadingThenShownWithTheRoomItWasAskedFor() = runBlocking<Unit> {
        val gate = CompletableDeferred<Unit>()
        val m = card { _, _ ->
            gate.await()
            userCard(bio = "secret bio", statusText = "secret status")
        }
        waitUntil("asked") { asked.isNotEmpty() }
        assertTrue(m.state.value.loading)
        assertNull(m.state.value.card)
        gate.complete(Unit)
        val s = m.state.await("shown") { it.card != null }
        assertFalse(s.loading)
        assertNull(s.failure)
        assertEquals(listOf("u-bob|R"), asked.toList())
        // Nothing is asked again by itself, and Retry does nothing on a shown card.
        m.retry()
        assertEquals(1, asked.size)
        assertFalse(s.toString().contains("secret"))
        assertFalse(m.toString().contains("bob"))
    }

    @Test
    fun anUnknownUserSaysSoWithoutRetry() = runBlocking<Unit> {
        val m = card(UserRef.Username("ghost")) { _, _ -> throw FfiException.Refused(Refusal.UNKNOWN_USER) }
        val s = m.state.await("failed") { it.failure != null }
        assertEquals(CardFailure(text("mobile.card.unknown_user"), retry = false), s.failure)
        m.retry()
        assertEquals(listOf("ghost|R"), asked.toList())
        val bad = card { _, _ -> throw FfiException.InvalidArgument("too long") }
        assertEquals(text("mobile.card.unknown_user"), bad.state.await("bad") { it.failure != null }.failure!!.text)
    }

    @Test
    fun aFailureOffersRetryAndARateLimitAfterItsWait() = runBlocking<Unit> {
        var fail = true
        val m = card { _, _ -> if (fail) throw FfiException.Network("down") else userCard() }
        val s = m.state.await("failed") { it.failure != null }
        assertTrue(s.failure!!.retry)
        assertTrue(s.canRetry)
        fail = false
        m.retry()
        m.state.await("shown") { it.card != null }
        assertEquals(2, asked.size)

        val limited = card { _, _ -> throw FfiException.RateLimited(150u) }
        val l = limited.state.await("limited") { it.failure != null }
        assertTrue(l.failure!!.retry)
        assertFalse(l.canRetry)
        limited.retry()
        assertEquals(3, asked.size)
        limited.state.await("its wait over") { it.canRetry }
    }

    @Test
    fun closingACardCancelsItsCallAndALateAnswerIsNotShown() = runBlocking<Unit> {
        val cancelled = CompletableDeferred<Unit>()
        val m = card { _, _ ->
            try {
                awaitCancellation()
            } finally {
                cancelled.complete(Unit)
            }
        }
        waitUntil("asked") { asked.isNotEmpty() }
        m.close()
        waitUntil("cancelled") { cancelled.isCompleted }
        assertTrue(m.state.value.loading)
        assertNull(m.state.value.card)
    }

    @Test
    fun aPanelIsInFrontOnlyWithNothingOverIt() {
        val room = OpenRoom("s", "R")
        val panels = OpenPanels("s", "R", listOf(PanelKind.DETAILS, PanelKind.MEMBERS))
        val nav = NavState(selected = "s", room = room, panels = panels)
        assertEquals(PanelKey(room, PanelKind.MEMBERS), PanelRules.frontKey(nav))
        assertNull(PanelRules.frontKey(nav.copy(panels = panels.copy(front = false))))
        assertNull(PanelRules.frontKey(nav.copy(search = OpenSearch("s", "R"))))
        assertEquals(PanelKey(room, PanelKind.MEMBERS), PanelRules.frontKey(nav.copy(search = OpenSearch("s", "R", front = false))))
        assertNull(PanelRules.frontKey(nav.copy(thread = OpenThread("s", "R", "t"))))
        assertNull(PanelRules.frontKey(nav.copy(threadList = OpenThreadList("s", "R"))))
        assertNull(PanelRules.frontKey(nav.copy(accountScreen = "s")))
        assertNull(PanelRules.frontKey(nav.copy(room = OpenRoom("s", "B"))))
        assertNull(PanelRules.frontKey(NavState(selected = "s", room = room)))
    }

    // The members

    private fun members(pauseMs: Long = 20, front: Boolean = true, answer: (MembersQuery) -> MembersPage = { q ->
        MembersPage((0 until 2).map { memberRow("${q.onlineOnly}-${q.text}-${q.offset}-$it") }, 40u, (q.offset + 25u).takeIf { it < 50u })
    }) = Members(OpenRoom("s", "R"), child(), pauseMs, { q ->
        val k = "${q.onlineOnly}|${q.text}|${q.offset}"
        asked += k
        try {
            gates[k]?.await()
        } catch (e: CancellationException) {
            cancelled += k
            throw e
        }
        answer(q)
    }, {}, front)

    @Test
    fun theMembersAreAskedAtOnceWithTheirTotalAndPagedOncePerReach() = runBlocking<Unit> {
        val m = members()
        val first = m.state.await("first page") { it.loaded && it.hits.size == 2 }
        assertEquals(listOf("false||0"), asked.toList())
        assertEquals(40uL, first.total)
        assertEquals(text("mobile.members.title", "count" to 40L), MembersRules.title(first.total))
        assertEquals(text("room_panel.members"), MembersRules.title(null))
        val gate = CompletableDeferred<Unit>().also { gates["false||25"] = it }
        m.reachedEnd()
        waitUntil("asked") { "false||25" in asked }
        // Reached again while the page is asked: nothing more (counted after its answer).
        m.reachedEnd()
        gate.complete(Unit)
        m.state.await("second page") { it.hits.size == 4 && !it.loading }
        m.reachedEnd()
        assertEquals(listOf("false||0", "false||25"), asked.toList())
    }

    @Test
    fun onlineOnlyAndATextReplaceTheRowsAndAnOlderAnswerIsIgnored() = runBlocking<Unit> {
        val m = members()
        m.state.await("all") { it.loaded && it.hits.size == 2 }
        val slow = CompletableDeferred<Unit>().also { gates["true||0"] = it }
        m.filter(true)
        waitUntil("online asked") { "true||0" in asked }
        assertTrue(MembersRules.onlineOnly(m.state.value))
        assertTrue(m.state.value.hits.isEmpty())
        assertNull(m.state.value.total)
        // A text before the online page answered: only the text's answer shows, of online members.
        m.type(" ali ")
        val s = m.state.await("by text") { it.loaded && it.hits.size == 2 }
        assertTrue(s.hits.all { it.userId.startsWith("true-ali-0-") })
        // The older call's coroutine was cancelled by the newer query.
        assertTrue("true||0" in cancelled)
        slow.complete(Unit)
        assertTrue(m.state.value.hits.all { it.userId.startsWith("true-ali-0-") })
        assertTrue("true|ali|0" in asked)
        assertEquals(text("room_panel.no_members"), MembersRules.nothing(m.state.value))
        // Off again: all members, at once.
        m.filter(false)
        m.type("")
        m.state.await("all again") { it.loaded && it.hits.all { r -> r.userId.startsWith("false--0-") } }
        assertEquals(text("mobile.details.nothing"), MembersRules.nothing(m.state.value))
    }

    @Test
    fun aRoomWhoseMembersCannotBeSeenSaysSo() = runBlocking<Unit> {
        val m = members(answer = { throw FfiException.Refused(Refusal.NOT_ALLOWED) })
        val s = m.state.await("refused") { it.error != null }
        assertEquals(SearchFailure(text("mobile.members.not_allowed"), retry = false), s.error)
        assertEquals(SearchFooter.FAILED, MessageSearchRules.footer(s))
        val failed = members(answer = { throw FfiException.Network("down") }).state.await("failed") { it.error != null }
        assertTrue(failed.error!!.retry)
    }

    @Test
    fun aListBehindAnotherScreenAsksOnlyInFrontAndAPullAsksAgain() = runBlocking<Unit> {
        val m = members(front = false)
        // A fixed wait only bounds the window in which nothing may be asked.
        Thread.sleep(100)
        assertTrue(asked.isEmpty())
        m.refresh()
        Thread.sleep(50)
        assertTrue(asked.isEmpty())
        m.toFront()
        m.state.await("asked in front") { it.loaded }
        assertEquals(listOf("false||0"), asked.toList())
        m.refresh()
        waitUntil("asked again") { asked.size == 2 }
        m.state.await("answered again") { it.loaded && !it.loading }
        assertEquals(listOf("false||0", "false||0"), asked.toList())
    }
}
