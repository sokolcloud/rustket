package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.BlockAction
import io.github.sokolcloud.rustket.ffi.BlockIgnore
import io.github.sokolcloud.rustket.ffi.BlockOutcome
import io.github.sokolcloud.rustket.ffi.Blocking
import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.IgnoreAction
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.MemberAction
import io.github.sokolcloud.rustket.ffi.MemberActions
import io.github.sokolcloud.rustket.ffi.MuteAction
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.RoleAction
import io.github.sokolcloud.rustket.ffi.UserCard
import io.github.sokolcloud.rustket.ffi.UserRef
import io.github.sokolcloud.rustket.waitUntil
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.job
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

fun memberActions(
    owner: RoleAction = RoleAction.NOT_OFFERED,
    moderator: RoleAction = RoleAction.NOT_OFFERED,
    leader: RoleAction = RoleAction.NOT_OFFERED,
    mute: MuteAction = MuteAction.NOT_OFFERED,
    remove: Boolean = false,
    ignore: IgnoreAction = IgnoreAction.NOT_OFFERED,
) = MemberActions(owner, moderator, leader, mute, remove, ignore)

/**
 * A member's actions on their card (`UserCard.member`, `Room.member_action`): what is offered,
 * what asks first, one action at a time, the card read again and the sentence of each outcome,
 * the call carried to its end when the card closes (a failure then said by the room's screen),
 * nothing sent by the app itself.
 */
class MemberActionsTest {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    /** The app's scope: an action runs here, not in the card's. */
    private val appScope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val loads = CopyOnWriteArrayList<String>()
    private val acts = CopyOnWriteArrayList<String>()
    private val answered = CopyOnWriteArrayList<String>()
    private val posted = CopyOnWriteArrayList<LocalizedText>()
    /** How often the room's members list was asked to be read again. */
    private val membersRead = AtomicInteger()
    @Volatile private var cardAnswer: () -> UserCard = { userCard(member = everything()) }
    @Volatile private var actAnswer: (MemberAction) -> Unit = {}
    @Volatile private var gate: CompletableDeferred<Unit>? = null
    /** Holds the card's reading (set: each read waits for it). */
    @Volatile private var loadGate: CompletableDeferred<Unit>? = null

    @After
    fun stop() {
        scope.cancel()
        appScope.cancel()
    }

    private fun everything() = memberActions(RoleAction.SET, RoleAction.REMOVE, RoleAction.SET, MuteAction.MUTE, true, IgnoreAction.IGNORE)

    /** How `Account.block_person` answers a card opened from a room; null: the card has no such call. */
    @Volatile private var blockAnswer: (() -> BlockOutcome)? = null

    private fun card(withRoom: Boolean = true, members: Boolean = true): UserCardModel = UserCardModel(
        "srv",
        UserRef.Id("u-bob"),
        "R",
        CoroutineScope(scope.coroutineContext + SupervisorJob()),
        { _, _ ->
            loads += "load"
            loadGate?.await()
            cardAnswer()
        },
        {},
        act = if (!withRoom) null else { action, userId, username ->
            acts += "$action|$userId|$username"
            // As the facade's call: a cancelled caller stops waiting (the call itself goes on).
            try {
                gate?.await()
                actAnswer(action)
            } finally {
                answered += "$action"
            }
        },
        actionScope = appScope,
        post = { posted += it },
        membersChanged = { membersRead.incrementAndGet() },
        members = members,
        blockPerson = blockAnswer?.let {
            { userId, username, on ->
                acts += "person $on|$userId|$username"
                gate?.await()
                blockAnswer!!()
            }
        },
    )

    private suspend fun shown(m: UserCardModel) = m.state.await("shown") { it.card != null && !it.loading }

    /**
     * The card after an action's answer, read a second time. The count of reads is waited for by
     * itself: it is no part of the state, and the state after the second read equals the one before
     * it, which a state flow does not say twice. From the second read's start the card is `loading`
     * until its answer.
     */
    private suspend fun UserCardModel.readAgain(what: String): CardState {
        waitUntil(what) { loads.size == 2 }
        return state.await(what) { it.said != null && !it.loading && it.card != null }
    }

    // What is offered

    @Test
    fun eachOfferedActionIsShownAndNoOther() = runBlocking<Unit> {
        assertEquals(emptyList<MemberAction>(), MemberRules.offered(null))
        assertEquals(emptyList<MemberAction>(), MemberRules.offered(memberActions()))
        assertEquals(listOf(MemberAction.SET_OWNER), MemberRules.offered(memberActions(owner = RoleAction.SET)))
        assertEquals(listOf(MemberAction.REMOVE_OWNER), MemberRules.offered(memberActions(owner = RoleAction.REMOVE)))
        assertEquals(listOf(MemberAction.SET_MODERATOR), MemberRules.offered(memberActions(moderator = RoleAction.SET)))
        assertEquals(listOf(MemberAction.REMOVE_MODERATOR), MemberRules.offered(memberActions(moderator = RoleAction.REMOVE)))
        assertEquals(listOf(MemberAction.SET_LEADER), MemberRules.offered(memberActions(leader = RoleAction.SET)))
        assertEquals(listOf(MemberAction.REMOVE_LEADER), MemberRules.offered(memberActions(leader = RoleAction.REMOVE)))
        assertEquals(listOf(MemberAction.MUTE), MemberRules.offered(memberActions(mute = MuteAction.MUTE)))
        assertEquals(listOf(MemberAction.UNMUTE), MemberRules.offered(memberActions(mute = MuteAction.UNMUTE)))
        // The account does not know: both, as the desktop.
        assertEquals(listOf(MemberAction.MUTE, MemberAction.UNMUTE), MemberRules.offered(memberActions(mute = MuteAction.EITHER)))
        assertEquals(listOf(MemberAction.REMOVE), MemberRules.offered(memberActions(remove = true)))
        assertEquals(listOf(MemberAction.IGNORE), MemberRules.offered(memberActions(ignore = IgnoreAction.IGNORE)))
        assertEquals(listOf(MemberAction.UNIGNORE), MemberRules.offered(memberActions(ignore = IgnoreAction.UNIGNORE)))
        assertEquals(
            listOf(MemberAction.SET_OWNER, MemberAction.REMOVE_MODERATOR, MemberAction.SET_LEADER, MemberAction.MUTE, MemberAction.REMOVE, MemberAction.IGNORE),
            MemberRules.offered(everything()),
        )
        // The card offers what `member` offers; nothing without it, nothing without a room's handle.
        val m = card()
        assertEquals(MemberRules.offered(everything()), m.actions(shown(m)))
        cardAnswer = { userCard(member = null) }
        val none = card()
        assertTrue(none.actions(shown(none)).isEmpty())
        cardAnswer = { userCard(member = everything()) }
        val noRoom = card(withRoom = false)
        assertTrue(noRoom.actions(shown(noRoom)).isEmpty())
        // A tap on what is not offered sends nothing.
        noRoom.run(MemberAction.REMOVE)
        cardAnswer = { userCard(member = memberActions(owner = RoleAction.SET)) }
        val only = card()
        shown(only)
        only.run(MemberAction.REMOVE)
        only.run(MemberAction.REMOVE_OWNER)
        assertTrue(acts.isEmpty())
    }

    @Test
    fun onlyMakingAnOwnerMutingRemovingAndBlockingAskFirstNamingThePersonAndTheRoom() {
        for (a in MemberAction.entries) {
            val asks = a == MemberAction.SET_OWNER || a == MemberAction.MUTE || a == MemberAction.REMOVE || a == MemberAction.BLOCK
            assertEquals("$a", asks, MemberRules.confirms(a))
            val q = MemberRules.question(a, "Bob", "general")
            assertEquals("$a", asks, q != null)
            q?.let(::assertResolvable)
            assertResolvable(MemberRules.label(a))
            assertResolvable(MemberRules.done(a, "Bob"))
            assertEquals("$a", a == MemberAction.REMOVE || a == MemberAction.BLOCK, MemberRules.destructive(a))
        }
        // Blocking: the desktop's question, naming the person only (the direct room is theirs); Unblock does not ask.
        assertEquals(text("moderation.confirm_block", "user" to "Bob"), MemberRules.question(MemberAction.BLOCK, "Bob", "general"))
        assertNull(MemberRules.question(MemberAction.UNBLOCK, "Bob", "general"))
        assertEquals(text("moderation.block"), MemberRules.label(MemberAction.BLOCK))
        assertEquals(text("moderation.unblock"), MemberRules.label(MemberAction.UNBLOCK))
        assertEquals(text("moderation.done_blocked", "user" to "Bob"), MemberRules.done(MemberAction.BLOCK, "Bob"))
        assertEquals(text("moderation.done_unblocked", "user" to "Bob"), MemberRules.done(MemberAction.UNBLOCK, "Bob"))
        assertEquals(text("room_panel.confirm_remove", "user" to "Bob", "room" to "general"), MemberRules.question(MemberAction.REMOVE, "Bob", "general"))
        assertEquals(text("room_panel.confirm_mute", "user" to "Bob", "room" to "general"), MemberRules.question(MemberAction.MUTE, "Bob", "general"))
        assertEquals(text("mobile.member.confirm_owner", "user" to "Bob", "room" to "general"), MemberRules.question(MemberAction.SET_OWNER, "Bob", "general"))
        // A team's main room removes from the team.
        assertEquals(text("room_panel.remove_from_team"), MemberRules.label(MemberAction.REMOVE, team = true))
        assertEquals(text("room_panel.remove_from_room"), MemberRules.label(MemberAction.REMOVE))
        assertResolvable(text("mobile.member.this_room"))
        // A room without a name: "from this room" and "in this room" each in their own case.
        assertEquals(text("mobile.member.this_room_from"), MemberRules.thisRoom(MemberAction.REMOVE))
        assertEquals(text("mobile.member.this_room_from"), MemberRules.thisRoom(MemberAction.SET_OWNER))
        assertEquals(text("mobile.member.this_room"), MemberRules.thisRoom(MemberAction.MUTE))
        assertResolvable(MemberRules.thisRoom(MemberAction.REMOVE))
    }

    @Test
    fun blockOrUnblockFollowsTheMembersActionsWhereTheCardOffersIt() = runBlocking<Unit> {
        assertEquals(MemberAction.BLOCK, MemberRules.blockOffered(BlockAction.BLOCK))
        assertEquals(MemberAction.UNBLOCK, MemberRules.blockOffered(BlockAction.UNBLOCK))
        assertNull(MemberRules.blockOffered(BlockAction.NOT_OFFERED))
        cardAnswer = { userCard(member = memberActions(ignore = IgnoreAction.IGNORE), block = BlockAction.BLOCK) }
        val m = card()
        assertEquals(listOf(MemberAction.IGNORE, MemberAction.BLOCK), m.actions(shown(m)))
        cardAnswer = { userCard(member = null, block = BlockAction.UNBLOCK) }
        val blocked = card()
        assertEquals(listOf(MemberAction.UNBLOCK), blocked.actions(shown(blocked)))
        // Not offered: no row; without a room's handle: none.
        cardAnswer = { userCard(member = null) }
        val none = card()
        assertTrue(none.actions(shown(none)).isEmpty())
        cardAnswer = { userCard(member = null, block = BlockAction.BLOCK) }
        val noRoom = card(withRoom = false)
        assertTrue(noRoom.actions(shown(noRoom)).isEmpty())
        // A direct message's details: blocking only, never the member's actions.
        cardAnswer = { userCard(member = everything(), block = BlockAction.BLOCK) }
        val details = card(members = false)
        assertEquals(listOf(MemberAction.BLOCK), details.actions(shown(details)))
    }

    @Test
    fun aBlockRunsOnTheRoomSaysItAndTheCardReadAgainOffersUnblock() = runBlocking<Unit> {
        cardAnswer = { userCard(member = null, block = BlockAction.BLOCK) }
        val m = card()
        shown(m)
        // The card's answer after the block shows it.
        cardAnswer = { userCard(member = null, block = BlockAction.UNBLOCK) }
        m.run(MemberAction.BLOCK)
        val after = m.readAgain("blocked")
        assertEquals(listOf("BLOCK|u-bob|bob"), acts.toList())
        assertEquals(CardLine(text("moderation.done_blocked", "user" to "Bob"), error = false), after.said)
        assertEquals(listOf(MemberAction.UNBLOCK), m.actions(after))
        // A refused unblock: its sentence, the card read again.
        actAnswer = { throw FfiException.Refused(Refusal.NOT_ALLOWED) }
        m.run(MemberAction.UNBLOCK)
        m.state.await("refused") { it.said?.error == true && !it.loading }
        assertEquals(listOf("BLOCK|u-bob|bob", "UNBLOCK|u-bob|bob"), acts.toList())
        // Blocking where the card does not offer it sends nothing.
        m.run(MemberAction.BLOCK)
        Thread.sleep(50)
        assertEquals(2, acts.size)
    }

    @Test
    fun aCardOfAnyRoomOffersBlockByTheDirectMessageOfTheTwo() = runBlocking<Unit> {
        blockAnswer = { BlockOutcome(BlockIgnore.IGNORED, null) }
        cardAnswer = { userCard(member = memberActions(ignore = IgnoreAction.IGNORE), blocking = Blocking(BlockAction.BLOCK, ignores = true)) }
        val m = card()
        val s = shown(m)
        assertEquals(listOf(MemberAction.IGNORE, MemberAction.BLOCK), m.actions(s))
        // The question says what becomes of the messages in the room, where blocking changes that.
        assertEquals(text("mobile.block.confirm_here", "user" to "Bob"), m.question(MemberAction.BLOCK, s.card!!, "Bob", "general"))
        assertEquals(text("room_panel.confirm_mute", "user" to "Bob", "room" to "general"), m.question(MemberAction.MUTE, s.card!!, "Bob", "general"))
        assertNull(m.question(MemberAction.UNBLOCK, s.card!!, "Bob", "general"))
        val ignored = userCard(blocking = Blocking(BlockAction.BLOCK, ignores = false))
        assertEquals(text("mobile.block.confirm", "user" to "Bob"), m.question(MemberAction.BLOCK, ignored, "Bob", "general"))
        // In the direct message itself: its own action and question.
        cardAnswer = { userCard(block = BlockAction.BLOCK, blocking = Blocking(BlockAction.BLOCK, ignores = false)) }
        val direct = card()
        val d = shown(direct)
        assertEquals(listOf(MemberAction.BLOCK), direct.actions(d))
        assertEquals(text("moderation.confirm_block", "user" to "Bob"), direct.question(MemberAction.BLOCK, d.card!!, "Bob", "Bob"))
        direct.run(MemberAction.BLOCK)
        direct.state.await("blocked") { it.said != null }
        assertEquals(listOf("BLOCK|u-bob|bob"), acts.toList())
        // Not offered (oneself, no direct message to be had): the other actions stay.
        cardAnswer = { userCard(member = memberActions(ignore = IgnoreAction.IGNORE), canReport = true) }
        val none = card()
        assertEquals(listOf(MemberAction.IGNORE), none.actions(shown(none)))
        assertTrue(none.canReport())
        // Without a room's handle: blocking alone, the words saying nothing of a room.
        cardAnswer = { userCard(member = memberActions(ignore = IgnoreAction.IGNORE), blocking = Blocking(BlockAction.BLOCK, ignores = false)) }
        blockAnswer = { BlockOutcome(BlockIgnore.NOT_ASKED, null) }
        val noRoom = card(withRoom = false)
        val n = shown(noRoom)
        assertEquals(listOf(MemberAction.BLOCK), noRoom.actions(n))
        assertEquals(text("mobile.block.confirm", "user" to "Bob"), noRoom.question(MemberAction.BLOCK, n.card!!, "Bob", "this room"))
        noRoom.run(MemberAction.IGNORE)
        noRoom.run(MemberAction.BLOCK)
        assertEquals(text("moderation.done_blocked", "user" to "Bob"), noRoom.state.await("blocked") { it.said != null }.said!!.text)
        assertEquals(listOf("BLOCK|u-bob|bob", "person true|u-bob|bob"), acts.toList())
        // Without the account's call (a direct message's details) `blocking` offers nothing.
        blockAnswer = null
        cardAnswer = { userCard(blocking = Blocking(BlockAction.UNBLOCK, ignores = false)) }
        val details = card()
        assertTrue(details.actions(shown(details)).isEmpty())
    }

    @Test
    fun aBlockFromARoomIsSentOnceAndSaysWhatItDid() = runBlocking<Unit> {
        blockAnswer = { BlockOutcome(BlockIgnore.IGNORED, null) }
        cardAnswer = { userCard(member = memberActions(ignore = IgnoreAction.IGNORE), blocking = Blocking(BlockAction.BLOCK, ignores = true)) }
        val m = card()
        shown(m)
        cardAnswer = { userCard(member = memberActions(ignore = IgnoreAction.UNIGNORE), blocking = Blocking(BlockAction.UNBLOCK, ignores = false)) }
        gate = CompletableDeferred()
        m.run(MemberAction.BLOCK)
        m.run(MemberAction.BLOCK)
        assertEquals(MemberAction.BLOCK, m.state.value.busy)
        gate!!.complete(Unit)
        val after = m.readAgain("blocked")
        assertEquals(CardLine(text("mobile.block.done_here", "user" to "Bob"), error = false), after.said)
        assertEquals(listOf(MemberAction.UNIGNORE, MemberAction.UNBLOCK), m.actions(after))
        blockAnswer = { BlockOutcome(BlockIgnore.NOT_ASKED, null) }
        m.run(MemberAction.UNBLOCK)
        m.state.await("unblocked") { it.said?.text == text("moderation.done_unblocked", "user" to "Bob") }
        assertEquals(listOf("person true|u-bob|bob", "person false|u-bob|bob"), acts.toList())
    }

    @Test
    fun aBlockThatEndedHalfwaySaysSoAndTheCardOffersTheRest() = runBlocking<Unit> {
        blockAnswer = { BlockOutcome(BlockIgnore.IGNORED, ErrorInfo(ErrorKind.Refused(Refusal.NOT_ALLOWED), null)) }
        cardAnswer = { userCard(member = memberActions(ignore = IgnoreAction.IGNORE), blocking = Blocking(BlockAction.BLOCK, ignores = true)) }
        val m = card()
        shown(m)
        cardAnswer = { userCard(member = memberActions(ignore = IgnoreAction.UNIGNORE), blocking = Blocking(BlockAction.BLOCK, ignores = false)) }
        m.run(MemberAction.BLOCK)
        val after = m.readAgain("halfway")
        assertEquals(CardLine(text("mobile.block.half", "user" to "Bob", "why" to text("admin.not_allowed")), error = true), after.said)
        assertEquals(listOf(MemberAction.UNIGNORE, MemberAction.BLOCK), m.actions(after))
        // The card closed meanwhile: the room's screen says it.
        gate = CompletableDeferred()
        m.run(MemberAction.BLOCK)
        waitUntil("sent") { acts.size == 2 }
        m.close()
        gate!!.complete(Unit)
        waitUntil("posted") { posted.size == 1 }
        assertEquals(text("mobile.block.half", "user" to "Bob", "why" to text("admin.not_allowed")), posted.single())
    }

    @Test
    fun aLostAnswerIsNotKnownUntilTheCardReadAgainShowsTheChange() = runBlocking<Unit> {
        val block = userCard(blocking = Blocking(BlockAction.BLOCK, ignores = true))
        val unblock = userCard(blocking = Blocking(BlockAction.UNBLOCK, ignores = false))
        val half = BlockOutcome(BlockIgnore.IGNORED, ErrorInfo(ErrorKind.Timeout, null))
        val halfUnknown = text("mobile.block.half_unknown", "user" to "Bob")
        val unknown = text("mobile.block.unknown", "user" to "Bob")
        val hereDone = text("mobile.block.done_here", "user" to "Bob")
        val cases = listOf(
            // The card before, the call's end, the card after it, what is said.
            LostCase(block, { half }, unblock, CardLine(hereDone, error = false)),
            LostCase(block, { half }, block, CardLine(halfUnknown, error = true)),
            LostCase(block, { throw FfiException.Network("x") }, unblock, CardLine(text("moderation.done_blocked", "user" to "Bob"), error = false)),
            LostCase(block, { throw FfiException.Network("x") }, block, CardLine(unknown, error = true)),
            LostCase(unblock, { throw FfiException.Timeout() }, block, CardLine(text("moderation.done_unblocked", "user" to "Bob"), error = false)),
            LostCase(unblock, { throw FfiException.Timeout() }, unblock, CardLine(unknown, error = true)),
        )
        for ((i, c) in cases.withIndex()) {
            cardAnswer = { c.before }
            blockAnswer = c.end
            loads.clear()
            val m = card()
            shown(m)
            cardAnswer = { c.after }
            m.run(m.actions().single())
            assertEquals("case $i", c.said, m.readAgain("case $i").said)
        }
        // The card closed: the unknown end is said, never as a failure.
        cardAnswer = { block }
        blockAnswer = { half }
        gate = CompletableDeferred()
        val m = card()
        shown(m)
        m.run(MemberAction.BLOCK)
        m.close()
        gate!!.complete(Unit)
        waitUntil("posted") { posted.size == 1 }
        assertEquals(halfUnknown, posted.single())
    }

    private class LostCase(val before: UserCard, val end: () -> BlockOutcome, val after: UserCard, val said: CardLine)

    @Test
    fun aBlockThatCouldNotCollapseIsSaidWithTheCardClosedToo() = runBlocking<Unit> {
        cardAnswer = { userCard(blocking = Blocking(BlockAction.BLOCK, ignores = true)) }
        for ((ignore, said) in listOf(
            BlockIgnore.IGNORED to emptyList(),
            BlockIgnore.REFUSED to listOf(text("mobile.block.done_not_here", "user" to "Bob")),
        )) {
            blockAnswer = { BlockOutcome(ignore, null) }
            gate = CompletableDeferred()
            val m = card()
            shown(m)
            m.run(MemberAction.BLOCK)
            m.close()
            gate!!.complete(Unit)
            if (said.isEmpty()) Thread.sleep(50) else waitUntil("posted") { posted.isNotEmpty() }
            assertEquals("$ignore", said, posted.toList())
        }
    }

    @Test
    fun everyEndOfABlockFromARoomHasItsSentence() {
        fun end(o: BlockOutcome?, e: Throwable? = null) = MemberRules.blockOutcome(MemberAction.BLOCK, "Bob", o, e)
        val ends = listOf(
            end(BlockOutcome(BlockIgnore.IGNORED, null)) to "mobile.block.done_here",
            end(BlockOutcome(BlockIgnore.REFUSED, null)) to "mobile.block.done_not_here",
            end(BlockOutcome(BlockIgnore.NOT_ASKED, null)) to "moderation.done_blocked",
            end(BlockOutcome(BlockIgnore.IGNORED, ErrorInfo(ErrorKind.NotConnected, null))) to "mobile.block.half",
            end(null, FfiException.Refused(Refusal.NOT_ALLOWED)) to "admin.not_allowed",
            end(null, FfiException.Refused(Refusal.UNKNOWN_USER)) to "mobile.refusal.unknown_user",
            // Never "nothing was changed": a direct message may have been made.
            end(null, FfiException.NotConnected()) to "mobile.invite.not_connected",
            end(BlockOutcome(BlockIgnore.IGNORED, ErrorInfo(ErrorKind.Network, null))) to "mobile.block.half_unknown",
            end(null, FfiException.Network("x")) to "mobile.block.unknown",
            end(null, FfiException.Timeout()) to "mobile.block.unknown",
            end(null, FfiException.Server("x")) to "mobile.block.unknown",
            end(null, FfiException.AccountStopped()) to "mobile.block.unknown",
            end(null, IllegalStateException("x")) to "mobile.block.unknown",
            end(BlockOutcome(BlockIgnore.IGNORED, ErrorInfo(ErrorKind.Server, null))) to "mobile.block.half_unknown",
            end(BlockOutcome(BlockIgnore.IGNORED, ErrorInfo(ErrorKind.NotSignedIn, null))) to "mobile.block.half",
            end(BlockOutcome(BlockIgnore.IGNORED, ErrorInfo(ErrorKind.RateLimited(null), null))) to "mobile.block.half",
            end(null, FfiException.RateLimited(null)) to "errors.rate_limited",
            // The direct message went meanwhile, not the card's room: its actions stay.
            end(null, FfiException.UnknownRoom()) to "mobile.member.may_have_happened",
        )
        for ((o, key) in ends) {
            assertEquals(key, o.line.key)
            assertResolvable(o.line)
            assertFalse(key, o.actionsGone)
            assertEquals(key, key !in setOf("mobile.invite.not_connected", "errors.rate_limited"), o.readAgain)
        }
        assertResolvable(MemberRules.blockQuestion("Bob", ignores = true))
        assertResolvable(MemberRules.blockQuestion("Bob", ignores = false))
    }

    @Test
    fun reportUserIsOfferedWhereTheCardSaysWithOrWithoutARoom() = runBlocking<Unit> {
        cardAnswer = { userCard(canReport = true) }
        val m = card(withRoom = false)
        assertTrue(m.canReport(shown(m)))
        cardAnswer = { userCard(isMe = true) }
        val mine = card()
        assertFalse(mine.canReport(shown(mine)))
        assertResolvable(text("moderation.act_report_user"))
    }

    /** The confirmation's text scrolls (`DialogText`): a long name at a large font still shows its buttons. */
    @Test
    fun theQuestionSitsInAScrollingDialogText() {
        val rel = "src/main/kotlin/io/github/sokolcloud/rustket/ui/Admin.kt"
        val file = listOf(java.io.File(rel), java.io.File("app/$rel")).firstOrNull { it.isFile } ?: error("$rel not found")
        val code = SourceGuard.stripComments(file.readText())
        val rows = code.substringAfter("internal fun MemberActionRows(").substringBefore("\n}\n")
        assertTrue(rows.contains("val question = model.question(a, card, user, roomName ?: tr(MemberRules.thisRoom(a))) ?: return"))
        assertTrue(rows.contains("text = { DialogText { Text(tr(question)) } },"))
        assertTrue(rows.contains("if (MemberRules.confirms(a)) asking = a else model.run(a)"))
    }

    // Running one

    @Test
    fun oneActionAtATimeAndEachTapIsSentOnce() = runBlocking<Unit> {
        val m = card()
        shown(m)
        gate = CompletableDeferred()
        m.run(MemberAction.SET_OWNER)
        m.state.await("busy") { it.busy == MemberAction.SET_OWNER }
        waitUntil("sent") { acts.size == 1 }
        // While it runs: the same and another action do nothing.
        m.run(MemberAction.SET_OWNER)
        m.run(MemberAction.REMOVE)
        gate!!.complete(Unit)
        m.readAgain("done and read again")
        assertEquals(listOf("SET_OWNER|u-bob|bob"), acts.toList())
        // The next tap is sent, once.
        gate = null
        m.run(MemberAction.IGNORE)
        m.state.await("ignored") { it.busy == null && it.said?.text == MemberRules.done(MemberAction.IGNORE, "Bob") }
        assertEquals(listOf("SET_OWNER|u-bob|bob", "IGNORE|u-bob|bob"), acts.toList())
    }

    @Test
    fun aSecondTapAfterTheAnswerAndBeforeTheCardIsReadAgainSendsNothing() = runBlocking<Unit> {
        val m = card()
        shown(m)
        loadGate = CompletableDeferred()
        m.run(MemberAction.SET_OWNER)
        // Answered; the card is being read again and still shows the card from before the action.
        val between = m.state.await("answered, read again") { it.busy == null && it.said != null && it.loading }
        waitUntil("the second read") { loads.size == 2 }
        assertFalse(m.takesATap(between))
        m.run(MemberAction.SET_OWNER)
        m.run(MemberAction.REMOVE)
        loadGate!!.complete(Unit)
        val after = m.state.await("read again") { !it.loading && it.card != null }
        assertTrue(m.takesATap(after))
        appScope.coroutineContext.job.children.toList().forEach { it.join() }
        assertEquals(listOf("SET_OWNER|u-bob|bob"), acts.toList())
    }

    @Test
    fun eachOutcomeSaysItsSentenceInTheCardAndTheCardIsReadAgain() = runBlocking<Unit> {
        val mayHave = text("mobile.member.may_have_happened")
        // The outcome, its sentence, whether it is an error, whether the card is read again.
        val cases = listOf<Triple<Throwable?, LocalizedText, Boolean>>(
            Triple(null, text("room_panel.done_muted", "user" to "Bob"), true),
            Triple(FfiException.Refused(Refusal.NO_CHANGE), text("mobile.refusal.no_change"), true),
            Triple(FfiException.Refused(Refusal.LAST_OWNER), text("mobile.refusal.member_last_owner"), true),
            Triple(FfiException.Refused(Refusal.NOT_ALLOWED), text("admin.not_allowed"), true),
            Triple(FfiException.Refused(Refusal.UNKNOWN_USER), text("mobile.refusal.unknown_user"), true),
            // Nothing happened: not read again.
            Triple(FfiException.NotConnected(), text("mobile.admin.not_connected"), false),
            Triple(FfiException.RateLimited(5_000u), text("mobile.error.rate_limited_seconds", "count" to 5), false),
            Triple(FfiException.NotSignedIn(), text("mobile.error.not_signed_in"), false),
            // Not known: it may have been done; the card says so and reads the member again.
            Triple(FfiException.AccountStopped(), mayHave, true),
            Triple(FfiException.Network("x"), mayHave, true),
            Triple(FfiException.Timeout(), mayHave, true),
            Triple(FfiException.Server("x"), mayHave, true),
            Triple(FfiException.Internal("x"), mayHave, true),
        )
        for ((error, sentence, again) in cases) {
            loads.clear()
            acts.clear()
            actAnswer = { if (error != null) throw error }
            val m = card()
            shown(m)
            assertEquals(1, loads.size)
            m.run(MemberAction.MUTE)
            val after = m.state.await("$error said") { it.busy == null && it.said != null }
            assertEquals("$error", sentence, after.said!!.text)
            assertEquals("$error", error != null, after.said!!.error)
            assertResolvable(sentence)
            // The room's members list: read again when it was done or may have been, not after a refusal or `NotConnected`.
            assertEquals("$error: members list", if (error == null || sentence == mayHave) 1 else 0, membersRead.getAndSet(0))
            if (again) {
                m.readAgain("$error: read again")
            } else {
                // Not read: the card stays as it was.
                assertEquals("$error", 1, loads.size)
                assertTrue(m.actions().isNotEmpty())
            }
            // Never sent again by the app.
            assertEquals(1, acts.size)
            m.close()
        }
        assertTrue(posted.isEmpty())
    }

    @Test
    fun aMemberWhoLeftLosesTheActionsAndTheCardStays() = runBlocking<Unit> {
        actAnswer = { throw FfiException.Refused(Refusal.NOT_IN_ROOM) }
        val m = card()
        val before = shown(m)
        m.run(MemberAction.REMOVE)
        val after = m.state.await("said") { it.said != null }
        assertEquals(text("mobile.refusal.not_in_room"), after.said!!.text)
        assertTrue(after.actionsGone)
        assertTrue(m.actions().isEmpty())
        assertEquals(before.card, after.card)
        assertEquals(1, loads.size)
        // Nothing more can be sent from this card.
        m.run(MemberAction.SET_OWNER)
        assertEquals(1, acts.size)
    }

    @Test
    fun aMemberRemovedOrARoomGoneLosesTheActions() = runBlocking<Unit> {
        // Removed: the card read again still carries `member` (the facade's), the actions go all the same.
        val m = card()
        shown(m)
        m.run(MemberAction.REMOVE)
        val after = m.readAgain("removed and read again")
        assertEquals(text("room_panel.done_removed", "user" to "Bob"), after.said!!.text)
        assertTrue(after.card!!.member != null)
        assertTrue(m.actions().isEmpty())
        // Another action removes nothing of the card.
        loads.clear()
        val o = card()
        shown(o)
        o.run(MemberAction.SET_OWNER)
        o.readAgain("set and read again")
        assertTrue(o.actions().isNotEmpty())
        // The room gone: the actions go too, the card is not read.
        actAnswer = { throw FfiException.UnknownRoom() }
        val g = card()
        shown(g)
        g.run(MemberAction.MUTE)
        val gone = g.state.await("gone") { it.said != null }
        assertEquals(text("mobile.room.closed_gone"), gone.said!!.text)
        assertTrue(g.actions().isEmpty())
        g.run(MemberAction.SET_OWNER)
        appScope.coroutineContext.job.children.toList().forEach { it.join() }
        assertEquals(listOf("REMOVE|u-bob|bob", "SET_OWNER|u-bob|bob", "MUTE|u-bob|bob"), acts.toList())
        // The members list read again after the removal and the role, not after the room was gone.
        assertEquals(2, membersRead.get())
    }

    @Test
    fun closingTheCardDoesNotStopTheCallAndOnlyAFailureIsSaidByTheRoom() = runBlocking<Unit> {
        for ((error, said) in listOf<Pair<Throwable?, LocalizedText?>>(
            null to null,
            FfiException.Timeout() to text("mobile.member.may_have_happened"),
            FfiException.Refused(Refusal.LAST_OWNER) to text("mobile.refusal.member_last_owner"),
        )) {
            acts.clear()
            answered.clear()
            posted.clear()
            actAnswer = { if (error != null) throw error }
            val m = card()
            shown(m)
            gate = CompletableDeferred()
            m.run(MemberAction.REMOVE_MODERATOR)
            waitUntil("sent") { acts.size == 1 }
            m.close()
            gate!!.complete(Unit)
            waitUntil("answered") { answered.size == 1 }
            // The action's run has ended.
            appScope.coroutineContext.job.children.toList().forEach { it.join() }
            // The members list is read again also once the card is closed (done or not known; not after a refusal).
            assertEquals("$error: members list", if (error == null || error is FfiException.Timeout) 1 else 0, membersRead.getAndSet(0))
            if (said == null) {
                // Done: nothing more to say (the card is gone).
                assertTrue(posted.isEmpty())
            } else {
                waitUntil("said") { posted.isNotEmpty() }
                assertEquals(listOf(said), posted.toList())
            }
            // The closed card shows nothing of it and reads nothing.
            assertNull(m.state.value.said)
            assertEquals(1, acts.size)
            gate = null
        }
    }

    @Test
    fun aCardOpenedAgainSendsNothingByItself() = runBlocking<Unit> {
        val m = card()
        shown(m)
        gate = CompletableDeferred()
        m.run(MemberAction.SET_OWNER)
        waitUntil("sent") { acts.size == 1 }
        // A rotation keeps the model; a card opened again (or after a process death) is new and idle.
        val again = card()
        val s = shown(again)
        assertNull(s.busy)
        assertNull(s.said)
        gate!!.complete(Unit)
        m.state.await("done") { it.busy == null && it.said != null }
        assertEquals(1, acts.size)
        assertNull(again.state.value.said)
    }

    @Test
    fun aCardsStateWritesOutNoName() = runBlocking<Unit> {
        cardAnswer = { userCard(name = "Secret Name", username = "secretuser", member = everything()) }
        actAnswer = { throw FfiException.Network("x") }
        val m = card()
        shown(m)
        m.run(MemberAction.MUTE)
        val s = m.state.await("said") { it.said != null }
        for (written in listOf(s.toString(), m.toString())) {
            assertFalse(written, written.contains("Secret") || written.contains("secretuser"))
        }
    }

    @Test
    fun aSentenceOfANotKnownOutcomeAlsoForFailuresOutsideTheFacade() {
        val o = MemberRules.outcome(MemberAction.MUTE, "Bob", IllegalStateException("released"))
        assertEquals(text("mobile.member.may_have_happened"), o.line)
        assertTrue(o.readAgain)
        val gone = MemberRules.outcome(MemberAction.MUTE, "Bob", FfiException.UnknownRoom())
        assertEquals(text("mobile.room.closed_gone"), gone.line)
        assertFalse(gone.readAgain)
    }
}
