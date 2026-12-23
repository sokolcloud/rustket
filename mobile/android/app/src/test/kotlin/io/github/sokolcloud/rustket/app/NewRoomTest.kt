package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.Abilities
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.FindResults
import io.github.sokolcloud.rustket.ffi.FoundRoom
import io.github.sokolcloud.rustket.ffi.NameCheck
import io.github.sokolcloud.rustket.ffi.NewRoom
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.RoomKind
import io.github.sokolcloud.rustket.waitUntil
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withContext
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

private fun dm(rid: String, username: String, title: String = "Title $username") =
    FoundRoom(rid, RoomKind.Direct, title, username, "https://chat.example.com/avatar/$username", true, false, false)

private fun abilities(direct: Boolean = false, channel: Boolean = false, group: Boolean = false) =
    Abilities(createChannel = channel, createPrivate = group, createDirect = direct, directoryRooms = false, directoryPeople = false)

/** Starting conversations: the "new" entries, the people picker, the new room's form. */
class NewRoomTest {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)

    // The fakes: every call recorded; a call waits for its key's gate when one is set (not
    // cancellable, as a call that answers late).
    private val asked = CopyOnWriteArrayList<String>()
    private val checked = CopyOnWriteArrayList<String>()
    private val checkAnswered = CopyOnWriteArrayList<String>()
    private val created = CopyOnWriteArrayList<NewRoom>()
    private val gates = ConcurrentHashMap<String, CompletableDeferred<Unit>>()
    @Volatile private var findAnswer: (String) -> FindResults = { t -> results(people = listOf(foundPerson(t.removePrefix("@")))) }
    @Volatile private var checkAnswer: (String) -> NameCheck = { NameCheck.OK }
    @Volatile private var createAnswer: (NewRoom) -> String = { "RID" }

    @After
    fun stop() = scope.cancel()

    private fun sub() = CoroutineScope(scope.coroutineContext + SupervisorJob())

    private suspend fun gate(key: String) {
        gates[key]?.let { g -> withContext(NonCancellable) { g.await() } }
    }

    private fun picker(max: Int = 3, initial: List<Chosen> = emptyList()) = PeoplePicker(sub(), 20, { t ->
        asked += t
        gate("find:$t")
        findAnswer(t)
    }, {}, max, initial)

    private fun form(fields: FormFields = FormFields(), isPrivate: Boolean = false, pauseMs: Long = 20) = NewRoomForm(
        sub(),
        pauseMs,
        isPrivate,
        check = { name ->
            checked += name
            gate("check:$name")
            try {
                checkAnswer(name)
            } finally {
                checkAnswered += name
            }
        },
        makeRoom = { room ->
            created += room
            gate("create")
            createAnswer(room)
        },
        log = {},
        fields = fields,
        members = picker(max = NewRules.MAX_MEMBERS, initial = fields.members),
    )

    // The entries

    @Test
    fun theEntriesFollowTheAbilities() {
        assertFalse(NewRules.offered(abilities()))
        assertEquals(emptyList<NewKind>(), NewRules.entries(abilities()))
        assertEquals(listOf(NewKind.DIRECT), NewRules.entries(abilities(direct = true)))
        assertEquals(listOf(NewKind.CHANNEL, NewKind.PRIVATE), NewRules.entries(abilities(channel = true, group = true)))
        assertEquals(listOf(NewKind.DIRECT, NewKind.CHANNEL, NewKind.PRIVATE), NewRules.entries(abilities(true, true, true)))
        assertTrue(NewRules.offered(abilities(group = true)))
        assertEquals(7, NewRules.limit(NewKind.DIRECT))
        assertEquals(100, NewRules.limit(NewKind.CHANNEL))
        assertEquals(100, NewRules.limit(NewKind.PRIVATE))
    }

    @Test
    fun startOpensOnePersonOrAGroupDirectMessage() {
        val ann = Chosen("ann", "Ann")
        val bob = Chosen("bob", "Bob")
        assertNull(NewRules.directTarget(emptyList()))
        assertEquals(AppTarget.User("ann"), NewRules.directTarget(listOf(ann)))
        assertEquals(AppTarget.Users(listOf("ann", "bob")), NewRules.directTarget(listOf(ann, bob)))
        // "Opening…" names the first person and how many others.
        assertEquals("Ann", NewRules.directTitle(listOf(ann)))
        assertEquals("Ann +1", NewRules.directTitle(listOf(ann, bob)))
        assertEquals("Ann +2", NewRules.directTitle(listOf(ann, bob, Chosen("cid", "Cid"))))
        // More people than the server allows: the facade's InvalidArgument says so.
        assertEquals("mobile.new.too_many", TargetText.failure(FfiException.InvalidArgument("x"), AppTarget.Users(listOf("a", "b"))).key)
        assertEquals("directory.open_failed", TargetText.failure(FfiException.InvalidArgument("x"), AppTarget.Room("R")).key)
    }

    // The people picker

    @Test
    fun thePickerAsksForPeopleOnly() {
        assertEquals("@ann", NewRules.query("ann"))
        assertEquals("@ann", NewRules.query("  @ann "))
        assertEquals("", NewRules.query(" "))
        assertEquals("", NewRules.query("@"))
    }

    @Test
    fun thePickerTakesEachPersonOnceAndNoMoreThanItsLimit() {
        val p = picker(max = 2, initial = listOf(Chosen("ann", "Ann"), Chosen("ann", "Ann again")))
        assertEquals(listOf("ann"), p.chosen.value.map { it.username })
        assertFalse(p.choose(Chosen("ann", "Ann")))
        assertTrue(p.choose(Chosen("bob", "Bob")))
        assertTrue(p.full)
        assertFalse(p.choose(Chosen("cid", "Cid")))
        assertEquals(listOf("ann", "bob"), p.chosen.value.map { it.username })
        // A tap on a chosen row takes it back, and there is room again.
        p.toggle(Chosen("ann", "Ann"))
        assertEquals(listOf("bob"), p.chosen.value.map { it.username })
        p.toggle(Chosen("cid", "Cid"))
        assertEquals(listOf("bob", "cid"), p.chosen.value.map { it.username })
        p.remove("bob")
        assertEquals(listOf("cid"), p.chosen.value.map { it.username })
        // A restored list longer than the limit is cut to it.
        assertEquals(2, picker(max = 2, initial = listOf(Chosen("a", "A"), Chosen("b", "B"), Chosen("c", "C"))).chosen.value.size)
    }

    @Test
    fun thePickersRowsArePeopleAndDirectMessagesEachOnce() {
        val r = results(
            rooms = listOf(dm("D1", "bob"), foundRoom("C1"), dm("D2", "ann"), dm("D3", "")),
            people = listOf(foundPerson("ann"), foundPerson("cid", name = null)),
        )
        val rows = PickerLines.people(r, listOf(Chosen("bob", "Bob")))
        assertEquals(listOf("ann", "cid", "bob"), rows.map { it.person.username })
        assertEquals(listOf("Name ann", "cid", "Title bob"), rows.map { it.person.title })
        assertEquals(listOf(false, false, true), rows.map { it.chosen })
        assertEquals(emptyList<PickRow>(), PickerLines.people(null, emptyList()))
    }

    @Test
    fun thePickerNeverOffersTheUserNorAPersonTwice() {
        val r = results(
            rooms = listOf(dm("D0", "Alice", title = "Alice"), dm("D1", "bob"), dm("D2", "bob")),
            people = listOf(foundPerson("alice"), foundPerson("ann"), foundPerson("ann")),
        )
        // The user's own direct room (with oneself) and own name are not offered.
        val rows = PickerLines.people(r, emptyList(), me = "alice")
        assertEquals(listOf("ann", "bob"), rows.map { it.person.username })
        val keys = PickerLines.of(FindState("@a", r), "a", emptyList(), me = "alice").map { it.key }
        assertEquals(listOf("p:ann", "p:bob"), keys)
        // Named the same way from either source: the display name (a direct room's title), the user name beside it.
        assertEquals(listOf("Name ann", "Title bob"), rows.map { it.person.title })
    }

    @Test
    fun theFieldsTakeAtMostTheFacadesLimits() = runBlocking<Unit> {
        val f = form(pauseMs = 60_000)
        f.name("n".repeat(FormRules.MAX_NAME + 50))
        f.topic("t".repeat(FormRules.MAX_TOPIC + 50))
        assertEquals(FormRules.MAX_NAME, f.state.value.name.length)
        assertEquals(FormRules.MAX_TOPIC, f.fields().topic.length)
        // What the activity's state keeps is bounded too, also for restored fields.
        val restored = form(FormFields("é".repeat(300), "x".repeat(5_000)), pauseMs = 60_000)
        assertEquals("é".repeat(FormRules.MAX_NAME), restored.fields().name)
        assertEquals(FormRules.MAX_TOPIC, restored.fields().topic.length)
        // The picker's field: its `@` query stays one the facade takes.
        val p = picker()
        p.type("x".repeat(400))
        assertEquals(NewRules.MAX_PICKER_TEXT, p.typed.value.length)
        assertTrue(FindRules.askable(NewRules.query(p.typed.value)))
        assertEquals("ab", TextLimits.cut("ab", 2))
        assertEquals("a", TextLimits.cut("a\uD83D\uDE00", 1))
        assertEquals("a\uD83D\uDE00", TextLimits.cut("a\uD83D\uDE00b", 2))
    }

    @Test
    fun thePickersLinesBelongToTheTextOnScreen() {
        val answer = FindState("@ann", results(people = listOf(foundPerson("ann"))))
        assertEquals(listOf("p:ann"), PickerLines.of(answer, "ann", emptyList()).map { it.key })
        // Another text's answer is never shown: the text waits for its own.
        assertEquals(listOf(PickerItem.Asking), PickerLines.of(answer, "anna", emptyList()))
        assertEquals(listOf(PickerItem.Asking), PickerLines.of(FindState("@ann", asking = true), "ann", emptyList()))
        assertEquals(
            listOf("p:ann", "partial"),
            PickerLines.of(answer.copy(partial = true, canRetry = false), "ann", emptyList()).map { it.key },
        )
        assertEquals(listOf(PickerItem.Nothing), PickerLines.of(FindState("@zed", results()), "zed", emptyList()))
        assertEquals(emptyList<PickerItem>(), PickerLines.of(answer, " ", emptyList()))
    }

    @Test
    fun thePickersFieldAsksThePeopleScopeOnceTypingPauses() = runBlocking<Unit> {
        val p = picker()
        p.type("an")
        p.type("ann")
        val s = p.search.state.await("answer") { it.text == "@ann" && it.results != null }
        // Whatever went out before the pause, the field's text goes out with the people scope.
        assertEquals("@ann", asked.last())
        assertTrue(asked.all { it.startsWith("@") })
        assertEquals(listOf("ann"), PickerLines.of(s, p.typed.value, emptyList()).mapNotNull { (it as? PickerItem.Person)?.row?.person?.username })
        p.close()
    }

    // The form

    @Test
    fun theNameIsCheckedOncePausedAndCreateWaitsForOk() = runBlocking<Unit> {
        val f = form()
        assertEquals(NameState.Blank, f.state.value.nameState)
        assertFalse(FormRules.canCreate(f.state.value))
        val gate = CompletableDeferred<Unit>()
        gates["check:general"] = gate
        f.name(" general ")
        waitUntil("checked") { checked.size == 1 }
        assertEquals(NameState.Checking("general"), f.state.value.nameState)
        assertFalse(FormRules.canCreate(f.state.value))
        gate.complete(Unit)
        val s = f.state.await("ok") { it.nameState is NameState.Checked }
        assertEquals(NameState.Checked("general", NameCheck.OK), s.nameState)
        assertTrue(FormRules.canCreate(s))
        assertEquals("create_room.name_free", FormRules.nameLine(s.nameState)?.key)
        // Spaces only around the same name ask nothing again.
        f.name("general")
        assertTrue(FormRules.canCreate(f.state.value))
        assertEquals(listOf("general"), checked)
    }

    @Test
    fun takenAndInvalidNamesSayWhyAndCreateStaysOff() = runBlocking<Unit> {
        checkAnswer = { n -> if (n == "taken") NameCheck.TAKEN else NameCheck.INVALID }
        val f = form()
        f.name("taken")
        val t = f.state.await("taken") { it.nameState is NameState.Checked }
        assertEquals("create_room.err_name_taken", FormRules.nameLine(t.nameState)?.key)
        assertTrue(FormRules.nameBad(t.nameState))
        assertFalse(FormRules.canCreate(t))
        f.name("bad name")
        val i = f.state.await("invalid") { (it.nameState as? NameState.Checked)?.text == "bad name" }
        assertEquals("create_room.err_name_invalid", FormRules.nameLine(i.nameState)?.key)
        assertFalse(FormRules.canCreate(i))
        f.create()
        assertTrue(created.isEmpty())
    }

    @Test
    fun anAnswerForAnOlderNameIsIgnored() = runBlocking<Unit> {
        checkAnswer = { n -> if (n == "old") NameCheck.OK else NameCheck.TAKEN }
        val f = form(pauseMs = 1)
        val gate = CompletableDeferred<Unit>()
        gates["check:old"] = gate
        f.name("old")
        waitUntil("old asked") { "old" in checked }
        f.name("new")
        f.state.await("new") { (it.nameState as? NameState.Checked)?.text == "new" }
        gate.complete(Unit)
        waitUntil("old answered") { "old" in checkAnswered }
        // The late "Ok" for the old name changes nothing.
        val s = f.state.value
        assertEquals(NameState.Checked("new", NameCheck.TAKEN), s.nameState)
        assertFalse(FormRules.canCreate(s))
        // A typed name the old answer could match again is checked anew, not taken from it.
        val again = CompletableDeferred<Unit>()
        gates["check:old"] = again
        f.name("old")
        assertEquals(NameState.Checking("old"), f.state.value.nameState)
        assertFalse(FormRules.canCreate(f.state.value))
        again.complete(Unit)
        f.state.await("old again") { it.nameState == NameState.Checked("old", NameCheck.OK) }
        assertEquals(listOf("old", "new", "old"), checked)
    }

    @Test
    fun createSendsTheFieldsShowsBusyAndEndsWithTheRoomsId() = runBlocking<Unit> {
        val f = form(isPrivate = true)
        f.name("  team-x ")
        f.topic("  ")
        f.members.choose(Chosen("ann", "Ann"))
        f.members.choose(Chosen("bob", "Bob"))
        f.broadcast(true)
        f.readOnly(false)
        assertTrue(f.state.value.readOnly)
        f.state.await("ok") { FormRules.canCreate(it) }
        val gate = CompletableDeferred<Unit>()
        gates["create"] = gate
        f.create()
        waitUntil("created asked") { created.size == 1 }
        val busy = f.state.value
        assertTrue(busy.busy)
        assertFalse(FormRules.canCreate(busy))
        assertNull(busy.created)
        // A second tap while it runs asks nothing.
        f.create()
        gate.complete(Unit)
        val done = f.state.await("created") { it.created != null }
        assertEquals("RID", done.created)
        // Busy until the screen gives way to the room: nothing to tap meanwhile.
        assertTrue(done.busy)
        assertFalse(FormRules.canCreate(done))
        assertEquals(NewRoom(true, "team-x", null, listOf("ann", "bob"), readOnly = true, broadcast = true), created.single())
        // Broadcast off leaves read-only on, as the desktop's dialog; it can be switched again.
        f.broadcast(false)
        assertTrue(f.state.value.readOnly)
        f.readOnly(false)
        assertFalse(f.state.value.readOnly)
    }

    @Test
    fun eachRefusalStaysInTheFormWithItsSentence() = runBlocking<Unit> {
        val f = form()
        f.name("room")
        f.state.await("ok") { FormRules.canCreate(it) }
        createAnswer = { throw FfiException.Refused(Refusal.NAME_TAKEN) }
        f.create()
        val taken = f.state.await("taken") { !it.busy && created.size == 1 }
        assertEquals(NameState.Checked("room", NameCheck.TAKEN), taken.nameState)
        assertFalse(FormRules.canCreate(taken))

        f.name("room2")
        f.state.await("ok 2") { FormRules.canCreate(it) }
        createAnswer = { throw FfiException.Refused(Refusal.NAME_INVALID) }
        f.create()
        val invalid = f.state.await("invalid") { !it.busy && created.size == 2 }
        assertEquals(NameState.Checked("room2", NameCheck.INVALID), invalid.nameState)

        f.name("room3")
        f.state.await("ok 3") { FormRules.canCreate(it) }
        createAnswer = { throw FfiException.Refused(Refusal.NOT_ALLOWED) }
        f.create()
        val refused = f.state.await("not allowed") { !it.busy && created.size == 3 }
        assertEquals("create_room.not_allowed", refused.error?.key)
        assertNull(refused.created)
    }

    @Test
    fun anUnknownOutcomeSaysTheRoomMayExistAndOffersNoBlindRetry() = runBlocking<Unit> {
        for ((i, e) in listOf(FfiException.Network("down"), FfiException.Timeout(), FfiException.RateLimited(1_000u)).withIndex()) {
            val f = form()
            f.name("room")
            f.state.await("ok") { FormRules.canCreate(it) }
            createAnswer = { throw e }
            f.create()
            val s = f.state.await("unknown") { !it.busy && created.size == i + 1 }
            assertEquals("mobile.new.maybe_created", s.error?.key)
            assertTrue(s.unknownOutcome)
            assertFalse(FormRules.canCreate(s))
            f.create()
            assertEquals(i + 1, created.size)
            // Only a changed name, checked again, gives Create back.
            checkAnswer = { NameCheck.OK }
            f.name("room-2")
            val again = f.state.await("checked again") { (it.nameState as? NameState.Checked)?.text == "room-2" }
            assertNull(again.error)
            assertTrue(FormRules.canCreate(again))
            f.close()
        }
    }

    @Test
    fun anotherFailureSaysSoAndCreateMayBeTappedAgain() = runBlocking<Unit> {
        val f = form()
        f.name("room")
        f.state.await("ok") { FormRules.canCreate(it) }
        createAnswer = { throw FfiException.NotConnected() }
        f.create()
        val s = f.state.await("failed") { !it.busy && created.size == 1 }
        assertEquals("mobile.invite.not_connected", s.error?.key)
        assertFalse(s.unknownOutcome)
        assertTrue(FormRules.canCreate(s))
    }

    @Test
    fun aFailedCheckOffersRetryAfterTheWait() = runBlocking<Unit> {
        checkAnswer = { throw FfiException.RateLimited(60_000u) }
        val f = form()
        f.name("room")
        val s = f.state.await("failed") { it.nameState is NameState.Failed }
        assertFalse((s.nameState as NameState.Failed).canRetry)
        f.retryCheck()
        assertEquals(1, checked.size)
        assertFalse(FormRules.canCreate(s))
    }

    @Test
    fun restoredFieldsComeBackAndTheNameIsCheckedAtOnce() = runBlocking<Unit> {
        val fields = FormFields("saved", "a topic", listOf(Chosen("ann", "Ann")), readOnly = false, broadcast = true)
        val f = form(fields, pauseMs = 60_000)
        val s = f.state.await("checked") { it.nameState is NameState.Checked }
        assertEquals("saved", s.name)
        assertEquals("a topic", s.topic)
        assertTrue(s.readOnly)
        assertEquals(fields.copy(readOnly = true), f.fields())
        assertEquals(listOf("saved"), checked)
    }

    // Navigation and the saved state

    @Test
    fun theFormIsSavedWithItsFieldsTheDirectMessageScreenIsNot() {
        val form = FormFields("n", "t", listOf(Chosen("ann", "Ann")), true, false)
        val channel = NavState(selected = "S", create = OpenNew("S", NewKind.CHANNEL))
        val saved = SavedNav.of(channel, form = form)
        assertEquals(OpenNew("S", NewKind.CHANNEL), saved.create)
        assertEquals(form, saved.form)
        assertEquals(OpenNew("S", NewKind.CHANNEL), saved.applyTo(NavState()).create)
        // Restored only for the workspace restored with it.
        assertNull(saved.copy(selected = "T").applyTo(NavState()).create)
        val direct = SavedNav.of(NavState(selected = "S", create = OpenNew("S", NewKind.DIRECT)), form = form)
        assertNull(direct.create)
        assertNull(direct.form)
    }

    @Test
    fun startLeavesTheScreenAndStartsTheOpenInOneChangeOnce() {
        val key = OpenNew("S", NewKind.DIRECT)
        val nav = NavState(selected = "S", create = key)
        val first = OpenTarget("S", AppTarget.User("ann"), "Ann", 1)
        val started = ScreenRules.start(nav, key, first)
        assertNull(started.create)
        assertEquals(first, started.opening)
        // A second tap (or a creation's answer after the form was left): nothing changes.
        assertEquals(started, ScreenRules.start(started, key, first.copy(id = 2)))
        assertEquals(NavState(selected = "S"), ScreenRules.start(NavState(selected = "S"), key, first))
    }

    @Test
    fun theScreenIsOverTheListAndBackLeavesIt() {
        val nav = NavState(selected = "S", create = OpenNew("S", NewKind.PRIVATE))
        val screen = ScreenRules.decide(StartState.Started, nav, listOf("S"), io.github.sokolcloud.rustket.ffi.AccountPhase.SignedIn, false)
        assertEquals(Screen.New("S", NewKind.PRIVATE), screen)
        assertNull(ScreenRules.back(nav, screen)?.create)
        // A room opened over it (a link) shows first; back from the room returns to the form.
        val over = nav.copy(room = OpenRoom("S", "R"))
        assertEquals(Screen.Room("S", "R"), ScreenRules.decide(StartState.Started, over, listOf("S"), io.github.sokolcloud.rustket.ffi.AccountPhase.SignedIn, false))
    }
}
