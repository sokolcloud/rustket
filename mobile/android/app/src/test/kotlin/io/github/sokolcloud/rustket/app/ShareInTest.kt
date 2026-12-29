package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.HostLibrary
import io.github.sokolcloud.rustket.RestStub
import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.Abilities
import io.github.sokolcloud.rustket.ffi.Account
import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.AccountSnapshot
import io.github.sokolcloud.rustket.ffi.Connection
import io.github.sokolcloud.rustket.ffi.Encryption
import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.FindResults
import io.github.sokolcloud.rustket.ffi.FoundRoom
import io.github.sokolcloud.rustket.ffi.NameCheck
import io.github.sokolcloud.rustket.ffi.NewRoom
import io.github.sokolcloud.rustket.ffi.PushState
import io.github.sokolcloud.rustket.ffi.PushStatus
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.RoomKind
import io.github.sokolcloud.rustket.ffi.RoomObserver
import io.github.sokolcloud.rustket.ffi.Rustket
import io.github.sokolcloud.rustket.ffi.SyncStatus
import io.github.sokolcloud.rustket.ffi.TargetRooms
import io.github.sokolcloud.rustket.waitUntil
import java.io.ByteArrayInputStream
import java.io.File
import java.io.InputStream
import java.nio.file.Files
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import kotlinx.coroutines.withTimeoutOrNull
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

/**
 * What another app shared, over [AppCore] with a real `Rustket`, the REST stub and fake room handles:
 * the page that asks for the room, the text and the files in the room picked, the copies on the disk,
 * and what happens where nothing can be taken.
 */
class ShareInTest {
    private val stubs = CopyOnWriteArrayList<RestStub>()
    private val rustkets = CopyOnWriteArrayList<Rustket>()
    private val rooms = ConcurrentHashMap<String, FakeRoom>()
    private val logged = CopyOnWriteArrayList<String>()
    private val asked = CopyOnWriteArrayList<String>()
    private val outgoing: File = Files.createTempDirectory("outgoing").toFile()

    @Volatile
    private var refusing = false

    @Volatile
    private var answer: () -> FindResults = { found("B") }
    private lateinit var core: AppCore

    private val calls = object : StartCalls {
        override suspend fun openTarget(account: Account, target: AppTarget, observer: RoomObserver): RoomHandle = open("open", target, observer)

        override suspend fun openTargetFor(account: Account, target: AppTarget, rooms: TargetRooms, observer: RoomObserver): RoomHandle {
            if (refusing) throw FfiException.EncryptionRequired()
            return open("open for $rooms", target, observer)
        }

        private fun open(how: String, target: AppTarget, observer: RoomObserver): RoomHandle {
            val rid = (target as AppTarget.Room).rid
            asked += "$how:$rid"
            return room(rid).also { it.observer = observer }
        }

        override suspend fun forwardTargets(account: Account, text: String, rooms: TargetRooms): FindResults {
            asked += "find $rooms:$text"
            return answer()
        }

        override suspend fun createRoom(account: Account, room: NewRoom): String = throw AssertionError("no create")

        override suspend fun checkRoomName(account: Account, name: String): NameCheck = throw AssertionError("no check")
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
            outgoing.deleteRecursively()
        }
        for (line in logged) assertFalse(line, SECRET in line)
    }

    private suspend fun started(acceptTerms: Boolean = true) {
        val r = Rustket.withMemorySecrets(HostLibrary.tempDirs(acceptTerms = acceptTerms)).also { rustkets += it }
        core = AppCore(
            r,
            debug = false,
            clock = { System.nanoTime() / 1_000_000 },
            log = { logged += it },
            searchPauseMs = 20,
            startCalls = calls,
            outgoingDir = outgoing,
        )
        core.launch()
        core.toForeground()
        core.lifecycle.state.await("started") { it == StartState.Started }
    }

    /** Another workspace, signed in or not; its id. */
    private suspend fun workspace(signIn: Boolean = true): String {
        val s = RestStub().apply {
            route("POST", "/api/v1/login", RestStub.Reply.fixture(200, "login_success.json"))
            route("POST", "/api/v1/logout", RestStub.Reply.json(200, """{"status":"success","data":{}}"""))
        }.also { stubs += it }
        val before = core.accounts.value.map { it.serverId }
        core.probe(s.url).use { core.addServer(it) }
        val entry = core.accounts.value.single { it.serverId !in before }
        entry.timed.await("options") { it.snapshot.phase is AccountPhase.SignedOut && it.snapshot.login?.options != null }
        if (signIn) {
            core.loginPassword(entry.serverId, "alice", "alicepass")
            entry.timed.await("signed in") { it.snapshot.phase == AccountPhase.SignedIn }
        }
        return entry.serverId
    }

    private suspend fun signedIn(): String {
        started()
        return workspace()
    }

    private suspend fun onScreen(id: String, rid: String): RoomSession {
        core.nav.await("room $rid") { it.room == OpenRoom(id, rid) && it.opening == null }
        val s = core.session.await("its session") { it?.key == OpenRoom(id, rid) }!!
        s.phase.await("open") { it == RoomPhase.Open }
        return s
    }

    private fun screen(): Screen {
        val nav = core.nav.value
        val ids = core.accounts.value.map { it.serverId }
        return ScreenRules.decide(StartState.Started, nav, ids, ScreenRules.selected(nav, ids)?.let { core.entry(it)!!.timed.value.snapshot.phase }, false)
    }

    private class Item(private val name: String, private val bytes: ByteArray, private val size: Long? = null, private val gate: CountDownLatch? = null) : PickedItem {
        override fun describe() = PickedMeta(name, "application/pdf", size)

        override fun open(): InputStream {
            gate?.await(30, TimeUnit.SECONDS)
            return ByteArrayInputStream(bytes)
        }
    }

    private fun item(name: String, gate: CountDownLatch? = null) = Item(name, ByteArray(100) { 1 }, gate = gate)

    private fun share(text: String? = null, vararg files: PickedItem, within: Boolean = false) =
        core.takeShare(SharedContent(text, false, files.toList(), 0, false), within)

    private suspend fun page(): OpenPick = core.nav.await("the page") { it.pick?.shared != null }.pick!!

    private suspend fun pickB(): OpenPick {
        val pick = page()
        val m = core.picker.await("its search") { it?.pick === pick }!!
        val find = m.search.state.await("answered") { !it.asking }
        core.pickRoom(pick, PickRules.rooms(find.results).single())
        return pick
    }

    /** The names of the copies on the disk. */
    private fun copies(): List<String> = files(outgoing).map { it.name }.sorted()

    /** No `walkTopDown`: it throws on a directory that is deleted meanwhile. */
    private fun files(dir: File): List<File> = dir.listFiles().orEmpty().flatMap { if (it.isDirectory) files(it) else listOfNotNull(it.takeIf(File::isFile)) }

    private fun said(): List<String> = core.messages.value.map { it.text.key }

    private fun source(path: String): String =
        SourceGuard.stripComments(listOf("src/main", "app/src/main").map { File("$it/kotlin/io/github/sokolcloud/rustket/$path") }.first { it.exists() }.readText())

    // The way in and back

    @Test
    fun aTextWaitsInTheRoomPickedBehindTheDraftAndIsNotSent() = runBlocking<Unit> {
        val id = signedIn()
        room("B").coreDraft = "half a sentence"
        val gate = CompletableDeferred<Unit>().also { room("B").draftGate = it }
        share(SECRET)
        val pick = page()
        assertEquals(Screen.Pick(pick), screen())
        assertEquals("a single workspace is not asked for", listOf(id), pick.accounts)
        pickB()
        val s = onScreen(id, "B")
        assertEquals("find WRITE:", asked.first())
        assertEquals("open for WRITE:B", asked.last())
        // Not before the draft is read, which comes only into an empty field.
        assertNull(withTimeoutOrNull(300) { s.composer.state.first { it.text.isNotEmpty() } })
        gate.complete(Unit)
        s.composer.state.await("the text") { it.text == "half a sentence\n$SECRET" }
        assertTrue(room("B").calls.none { it.startsWith("send") || it.startsWith("file") })
        assertNull(core.nav.value.pick)
        core.back(screen())
        assertEquals(Screen.Home(id), screen())
    }

    @Test
    fun backOnThePageLeadsToTheOtherAppAndLeavesTheAppAsItWas() = runBlocking<Unit> {
        val id = signedIn()
        core.openTarget(id, AppTarget.Room("A"), "A")
        val a = onScreen(id, "A")
        a.composer.type("half")
        share(null, item("a.pdf"))
        val pick = page()
        waitUntil("copied before a room is chosen") { copies() == listOf("a.pdf") }
        assertTrue(outgoing.list()!!.single().startsWith(Staging.SHARE_PREFIX))
        core.backFrom(screen())
        withTimeout(5_000) { core.leaves.first() }
        assertEquals(Screen.Room(id, "A"), screen())
        assertEquals("half", core.composer(OpenRoom(id, "A")).state.value.text)
        waitUntil("the copy goes") { copies().isEmpty() }
        // A tap that comes late finds the page gone, and takes nobody out of the app.
        core.pickRoom(pick, FoundLine.Room("B", RoomKind.Channel, "room B", "", joined = true, hidden = false, archived = false))
        core.back(Screen.Pick(pick))
        assertEquals(Screen.Room(id, "A"), screen())
        assertNull(withTimeoutOrNull(300) { core.leaves.first() })
    }

    @Test
    fun theRoomBeforeStaysUnderTheOnePicked() = runBlocking<Unit> {
        val id = signedIn()
        core.openTarget(id, AppTarget.Room("A"), "A")
        onScreen(id, "A").composer.type("half")
        share("x")
        pickB()
        onScreen(id, "B")
        core.back(screen())
        assertEquals("half", onScreen(id, "A").composer.state.value.text)
    }

    // Files

    @Test
    fun theFilesOpenTheSheetWithTheTextAndGoOnlyWithSend() = runBlocking<Unit> {
        val id = signedIn()
        share("look", item("a.pdf"), item("b.pdf"))
        pickB()
        val s = onScreen(id, "B")
        room("B").publish(timeline())
        val sheet = s.sheet.state.await("the files") { st -> st.items.size == 2 && st.items.none { it.copying } }
        assertEquals(listOf("a.pdf", "b.pdf"), sheet.items.map { it.name })
        assertEquals("look", s.sheet.state.await("the text") { it.text.isNotEmpty() }.text)
        assertEquals("", s.composer.state.value.text)
        assertTrue(room("B").calls.none { it.startsWith("file") })
        s.sheet.send()
        waitUntil("sent") { room("B").calls.filter { it.startsWith("file") } == listOf("file:a.pdf|look", "file:b.pdf|null") }
    }

    @Test
    fun theServersLimitCountsOnceTheRoomIsKnown() = runBlocking<Unit> {
        val id = signedIn()
        share(null, item("a.pdf"))
        pickB()
        val s = onScreen(id, "B")
        room("B").publish(timeline().let { it.copy(header = header(uploadMaxBytes = 99u)) })
        val item = s.sheet.state.await("refused") { st -> st.items.singleOrNull()?.problem != null }.items.single()
        assertEquals(FileProblem.TooLarge(99), item.problem)
        assertEquals("a.pdf", item.name)
        waitUntil("no copy stays") { copies().isEmpty() }
    }

    @Test
    fun aRoomMayBePickedWhileTheFilesAreCopied() = runBlocking<Unit> {
        val id = signedIn()
        val gate = CountDownLatch(1)
        share(null, item("a.pdf", gate))
        val copied = async { core.shareCopied() }
        pickB()
        val s = onScreen(id, "B")
        room("B").publish(timeline())
        assertTrue(s.sheet.state.await("the file") { it.items.isNotEmpty() }.items.single().copying)
        assertNull("the other app's permission is still needed", withTimeoutOrNull(300) { copied.await() })
        gate.countDown()
        s.sheet.state.await("copied") { it.canSend }
        withTimeout(5_000) { copied.await() }
        // Left without a send: nothing stays.
        core.back(screen())
        waitUntil("no copy stays") { copies().isEmpty() }
    }

    @Test
    fun aRoomLeftWhileTheFilesAreCopiedKeepsNoCopy() = runBlocking<Unit> {
        val id = signedIn()
        val gate = CountDownLatch(1)
        share(null, item("a.pdf", gate), item("b.pdf"))
        pickB()
        val s = onScreen(id, "B")
        room("B").publish(timeline())
        s.sheet.state.await("the files") { it.items.size == 2 }
        core.back(screen())
        gate.countDown()
        withTimeout(5_000) { core.shareCopied() }
        waitUntil("no copy stays") { outgoing.list()!!.isEmpty() }
    }

    @Test
    fun aNewerShareTakesTheOldersPlace() = runBlocking<Unit> {
        signedIn()
        share(null, item("a.pdf"))
        val first = page()
        waitUntil("copied") { copies() == listOf("a.pdf") }
        share(null, item("b.pdf"))
        core.nav.await("the newer page") { it.pick != null && it.pick !== first }
        waitUntil("only the newer copy") { copies() == listOf("b.pdf") }
    }

    @Test
    fun theCopiesOfAnEarlierProcessGoAtTheStart() {
        val old = File(outgoing, "${Staging.SHARE_PREFIX}old").apply { mkdir() }
        val file = File(old, "a.pdf").apply { writeText("x") }
        val before = System.currentTimeMillis()
        file.setLastModified(before - 60_000)
        old.setLastModified(before - 60_000)
        val now = File(outgoing, "${Staging.SHARE_PREFIX}now").apply { mkdir() }
        now.setLastModified(before + 1_000)
        val picked = File(outgoing, "picked").apply { mkdir() }
        picked.setLastModified(before - 60_000)
        assertEquals(1, Staging.sweep(outgoing, emptySet(), before + 2_000, avatarsBefore = before))
        assertEquals(setOf("${Staging.SHARE_PREFIX}now", "picked"), outgoing.list()!!.toSet())
    }

    // Where nothing can be taken

    @Test
    fun nobodySignedInKeepsNothingAndSaysSo() = runBlocking<Unit> {
        started()
        workspace(signIn = false)
        share(SECRET, item("a.pdf"))
        waitUntil("said") { said() == listOf("mobile.share_in.again") }
        waitUntil("no copy stays") { outgoing.list()!!.isEmpty() }
        assertNull(core.nav.value.pick)
        assertTrue("the sign-in is on screen", screen() is Screen.Login)
    }

    @Test
    fun thePendingTermsTakeNothing() = runBlocking<Unit> {
        started(acceptTerms = false)
        share(SECRET, item("a.pdf"))
        assertEquals(listOf("mobile.share_in.terms"), said())
        assertEquals(1, core.outsideDropped.get())
        core.acceptTerms()
        core.terms.await("accepted") { !it.pending }
        assertNull(core.nav.value.pick)
        assertTrue(outgoing.list()!!.isEmpty())
    }

    @Test
    fun aSignOutUnderThePageEndsTheShare() = runBlocking<Unit> {
        val id = signedIn()
        share(null, item("a.pdf"))
        page()
        core.picker.await("its search") { it != null }
        waitUntil("copied") { copies() == listOf("a.pdf") }
        core.entry(id)!!.account.logout(false)
        core.nav.await("the page left") { it.pick == null }
        waitUntil("said") { "mobile.share_in.again" in said() }
        waitUntil("no copy stays") { copies().isEmpty() }
    }

    @Test
    fun aRoomThatTakesNothingNowLeadsBackToThePage() = runBlocking<Unit> {
        val id = signedIn()
        refusing = true
        share("words", item("a.pdf"))
        val pick = pickB()
        val target = core.targetSession.await("the open") { it != null }!!
        val failed = target.state.await("refused") { it is TargetState.Failed } as TargetState.Failed
        assertResolvable(failed.why)
        refusing = false
        core.back(screen())
        assertEquals(Screen.Pick(pick), screen())
        waitUntil("copied") { copies() == listOf("a.pdf") }
        pickB()
        val s = onScreen(id, "B")
        room("B").publish(timeline())
        s.sheet.state.await("the file, the words") { it.canSend && it.text == "words" }
    }

    // Several workspaces, and what stands under the page

    @Test
    fun theWorkspaceIsChosenOnThePageAmongTheSignedInOnes() = runBlocking<Unit> {
        started()
        val out = workspace(signIn = false)
        val a = workspace()
        val b = workspace()
        core.select(out)
        share("x")
        val pick = page()
        assertEquals(listOf(a, b), pick.accounts)
        assertEquals("the one on screen is not signed in", a, pick.serverId)
        // Of one name both: told apart by their addresses, on the page too.
        assertEquals(2, pick.accounts.map { core.label(core.entry(it)!!) }.toSet().size)
        assertTrue(source("ui/PickRoom.kt").contains("core.entry(id)?.let(core::label)"))
        core.shareTo(pick, out)
        assertEquals(a, core.nav.value.pick!!.serverId)
        core.shareTo(pick, b)
        val other = core.nav.value.pick!!
        assertEquals("the app stays where it was", b to out, other.serverId to core.nav.value.selected)
        assertEquals(Screen.Pick(other), screen())
        pickB()
        assertEquals(b, core.nav.value.selected)
        onScreen(b, "B").composer.state.await("the text") { it.text == "x" }
    }

    @Test
    fun aSharePageStandsOverEverythingAndIsNeverSaved() {
        val pick = OpenPick.share("S", listOf("S"), Shared("x", emptyList()))
        val room = OpenRoom("S", "A")
        fun decide(nav: NavState, phase: AccountPhase = AccountPhase.SignedIn) = ScreenRules.decide(StartState.Started, nav, listOf("S", "T"), phase, debug = false)
        for (under in listOf(
            NavState(selected = "S"),
            NavState(selected = "S", room = room, thread = OpenThread("S", "A", "T")),
            NavState(selected = "S", room = room, accountScreen = "S"),
            NavState(selected = "S", addServer = AddServerRequest(1, null)),
        )) {
            val nav = ScreenRules.normal(ScreenRules.openShare(under, pick))
            assertEquals(Screen.Pick(pick), decide(nav))
            assertEquals(under, ScreenRules.back(nav, decide(nav)))
        }
        // Its workspace is gone.
        assertFalse(ScreenRules.decide(StartState.Started, NavState(selected = "T", pick = pick), listOf("T"), AccountPhase.SignedIn, debug = false) is Screen.Pick)
        val over = ScreenRules.openShare(NavState(selected = "S", room = room), pick)
        assertEquals("a room closed under it", pick, ScreenRules.normal(ScreenRules.dropRoom(over, room)).pick)
        assertEquals("over another workspace", pick, ScreenRules.normal(over.copy(selected = "T")).pick)
        assertNull("a notification's tap", ScreenRules.requested(over, room, null).pick)
        assertFalse(LayoutRules.besideList(decide(over)))
        assertEquals("never saved", NavState(selected = "S", room = room), SavedNav.of(over).applyTo(NavState()))
    }

    /** The process was started by the share while Android kept the state of its last screen. */
    @Test
    fun theSavedScreenComesBackUnderThePage() {
        val pick = OpenPick.share("S", listOf("S"), Shared("x", emptyList()))
        val fresh = NavState(atStart = "S")
        val saved = SavedNav(selected = "S", room = OpenRoom("S", "A"), accountScreen = null)
        val back = ScreenRules.openShare(saved.applyTo(ScreenRules.untouched(ScreenRules.openShare(fresh, pick))!!), pick)
        assertEquals(OpenRoom("S", "A") to pick, back.room to back.pick)
        assertEquals(fresh, ScreenRules.untouched(fresh))
        assertNull(ScreenRules.untouched(fresh.copy(selected = "S")))
        // Asked in another workspace than the one that comes back.
        val elsewhere = OpenPick.share("T", listOf("S", "T"), Shared("x", emptyList()))
        assertEquals("S", ScreenRules.openShare(saved.applyTo(ScreenRules.untouched(ScreenRules.openShare(fresh, elsewhere))!!), elsewhere).selected)
        assertNull(ScreenRules.untouched(ScreenRules.openShare(fresh.copy(room = OpenRoom("S", "B")), pick)))
        val core = source("app/AppCore.kt")
        assertTrue(core.contains("saved.applyTo(ScreenRules.untouched(it) ?: return it)"))
        assertTrue(core.contains("it.pick?.let { share -> ScreenRules.openShare(restored, share) } ?: restored"))
    }

    @Test
    fun aPictureThatWasOnScreenOpensAgainUnderThePage() {
        val room = OpenRoom("S", "A")
        val nav = NavState(selected = "S", room = room)
        val pick = OpenPick.share("S", listOf("S"), Shared("x", emptyList()))
        val page = ScreenRules.openShare(nav, pick)
        assertTrue("the page came after the room", ScreenRules.sameScreen(page, nav))
        assertTrue("it was left before the picture", ScreenRules.sameScreen(nav, page))
        assertFalse("another room", ScreenRules.sameScreen(page.copy(room = OpenRoom("S", "B")), nav))
        assertFalse("the page of a message", ScreenRules.sameScreen(ScreenRules.openPick(nav, OpenPick.forward(room, null, QuoteDraft("m", "a", "b"))), nav))
        val shown = ScreenRules.openMedia(page, OpenMedia(room, null, MediaKind.PICTURE, "https://chat/file-upload/1/x.png", "x.png"))
        fun decide(nav: NavState) = ScreenRules.decide(StartState.Started, nav, listOf("S"), AccountPhase.SignedIn, debug = false)
        assertEquals(Screen.Pick(pick), decide(shown))
        assertTrue(decide(ScreenRules.back(shown, decide(shown))!!) is Screen.Viewer)
        assertTrue(source("app/AppCore.kt").contains("navFlow.first { !ScreenRules.sameScreen(it, nav) }"))
    }

    /** A discussion that starts meanwhile opens only from its form on screen: over the page it would end the share. */
    @Test
    fun nothingUnderThePageCountsAsOnScreen() {
        val room = OpenRoom("S", "A")
        val form = ScreenRules.startDiscussion(NavState(selected = "S", room = room), room, "m")
        assertEquals(PanelKind.START_DISCUSSION, PanelRules.frontKey(form)?.kind)
        assertTrue(ScreenRules.showsRoom(form, listOf("S"), room))
        val page = ScreenRules.openShare(form, OpenPick.share("S", listOf("S"), Shared("x", emptyList())))
        assertNull(PanelRules.frontKey(page))
        assertFalse(ScreenRules.showsRoom(page, listOf("S"), room))
    }

    /** Whatever was on screen: a room, the list, the sign-in. */
    @Test
    fun backFromARoomOfAnotherWorkspaceLeadsToTheScreenBefore() {
        val pick = OpenPick.share("T", listOf("S", "T"), Shared("x", emptyList()))
        val opening = OpenTarget("T", AppTarget.Room("B"), "B", 1, pick = pick)
        for (phase in listOf(AccountPhase.SignedIn, AccountPhase.SignedOut(null))) {
            fun decide(nav: NavState) = ScreenRules.decide(StartState.Started, nav, listOf("S", "T"), phase, debug = false)
            val s = NavState(selected = "S")
            for (under in listOf(s, NavState(atStart = "S"), s.copy(room = OpenRoom("S", "A")), s.copy(addServer = ScreenRules.FIRST_SERVER))) {
                val opened = ScreenRules.openPicked(ScreenRules.openShare(under, pick), opening)
                val page = ScreenRules.back(opened, Screen.Opening("T", opened.opening!!))!!
                assertEquals(Screen.Pick(pick), decide(page))
                assertEquals(under, ScreenRules.back(page, decide(page)))
            }
        }
    }

    @Test
    fun tryingAnotherWorkspaceChangesNothingUnderThePage() = runBlocking<Unit> {
        started()
        val a = workspace()
        val b = workspace()
        core.select(a)
        core.openTarget(a, AppTarget.Room("A"), "A")
        val session = onScreen(a, "A")
        room("A").publish(timeline())
        session.sheet.add(listOf(item("mine.pdf")), null)
        session.sheet.state.await("chosen before") { it.canSend }
        val before = core.nav.value
        share("x")
        core.shareTo(page(), b)
        core.picker.await("the other's rooms") { it?.pick?.serverId == b }
        core.back(screen())
        assertEquals(before, core.nav.value)
        assertTrue("the same room and its files", core.session.value === session && session.sheet.state.value.canSend)
        assertEquals(emptyList<String>(), said())
    }

    /** The page stays with the keyboard's focus on it, and what was typed; the workspace left takes and shows nothing more. */
    @Test
    fun anotherWorkspaceIsChosenOnTheSamePage() = runBlocking<Unit> {
        started()
        val a = workspace()
        val b = workspace()
        core.select(a)
        share("x")
        val pick = page()
        val m = core.picker.await("its search") { it?.pick === pick }!!
        m.type("des ")
        val row = PickRules.rooms(m.search.state.await("answered") { it.text == "des" && !it.asking }.results).single()
        asked.clear()
        core.shareTo(pick, b)
        val other = core.nav.value.pick!!
        val n = core.picker.await("the other's rooms") { it?.pick === other }!!
        assertEquals("one page", PickRules.page(pick), PickRules.page(other))
        assertEquals("des ", n.typed)
        n.search.state.await("the same text there") { it.text == "des" && !it.asking }
        assertEquals(listOf("find WRITE:des"), asked.toList())
        fun said(m: RoomPicker) = m.search.state.value.let { m.outcome.next(it.text, null, PickRules.outcome(PickRules.lines(it, null)) != null) }
        assertTrue("a screen reader hears how the kept text's search ended", said(n))
        assertFalse("once", said(n))
        core.pickRoom(pick, row)
        m.type("more")
        assertEquals(other, core.nav.value.pick)
        assertNull("no room of the workspace left", core.nav.value.opening)
        assertEquals(null, m.search.state.value.results)
        assertEquals("des ", n.typed)

        share("y")
        val newer = core.nav.await("the newer page") { it.pick != null && it.pick !== other }.pick!!
        assertFalse("a page of its own", PickRules.page(newer) == PickRules.page(other))
        val fresh = core.picker.await("its search") { it?.pick === newer }!!
        assertEquals("", fresh.typed)
        fresh.search.state.await("its rooms") { it.results != null && !it.asking }
        assertFalse("nobody typed", said(fresh))

        val shell = source("ui/AppShell.kt")
        assertTrue(shell.contains("is Screen.Pick -> screen.pick.serverId.takeIf { screen.pick.shared == null }"))
        assertTrue(source("ui/PickRoom.kt").contains("title = { key(PickRules.page(screen.pick)) { PickField(m) } }"))
        assertTrue(source("ui/PickRoom.kt").contains("items(lines, key = { \"\$serverId \${it.key}\" })"))
        assertTrue("letters typed as it changed", source("ui/PickRoom.kt").contains("        m?.type(value.text)\n        onDispose {"))
        assertTrue(source("ui/PickRoom.kt").contains("LaunchedEffect(screen.pick) { if (screen.pick !== opened && list.firstVisibleItemIndex > CHOOSER) list.scrollToItem(CHOOSER) }"))
    }

    /** On Back, where Android puts it by itself, the next Enter would end the share. */
    @Test
    fun theKeyboardsFocusIsInTheFieldAsThePageOpensAndAsRetryGoes() {
        val page = source("ui/PickRoom.kt")
        val field = page.substringAfter("private fun PickField(").substringBefore("\n}\n")
        assertTrue(field.contains("LaunchedEffect(Unit) { if (fieldKeys()) focus.requestFocus() }"))
        assertTrue(page.contains("val partial = lines.any { it is SearchItem.Partial && it.canRetry }"))
        assertTrue(page.contains("FocusGoesAtOnce(partial, onPartial, reader = { top.takeAtOnce(partialStop) }) { m?.goToField() }"))
        assertTrue(page.contains("Modifier.onFocusChanged { onPartial.now = it.hasFocus }.readerStop(partialStop),"))
        assertTrue(source("ui/Find.kt").contains("TextButton(onClick = onRetry, enabled = canRetry, modifier = modifier)"))
    }

    @Test
    fun filesChosenInAnotherWorkspaceGoWithTheRoomPickedAndItIsSaid() = runBlocking<Unit> {
        started()
        val a = workspace()
        val b = workspace()
        core.select(a)
        core.openTarget(a, AppTarget.Room("A"), "A")
        val session = onScreen(a, "A")
        room("A").publish(timeline())
        session.sheet.add(listOf(item("mine.pdf")), null)
        session.sheet.state.await("chosen before") { it.canSend }
        // In the room's own workspace they wait under the room picked.
        share("x")
        pickB()
        onScreen(a, "B")
        core.back(screen())
        assertTrue(onScreen(a, "A").sheet.state.value.canSend)
        assertEquals(emptyList<String>(), said())
        refusing = true
        share("x")
        core.shareTo(page(), b)
        core.nav.await("the other's page") { it.pick?.serverId == b }
        pickB()
        waitUntil("said once") { said() == listOf("mobile.send_files.left") }
        waitUntil("they are gone") { copies().isEmpty() }
        // The room picked takes nothing: back to the page, and from it to the room before.
        core.targetSession.await("refused") { it != null }!!.state.await("refused") { it is TargetState.Failed }
        core.back(screen())
        assertEquals(b, (screen() as Screen.Pick).pick.serverId)
        core.back(screen())
        assertEquals(a to OpenRoom(a, "A"), core.nav.value.selected to core.nav.value.room)
        refusing = false
        share("x")
        core.shareTo(page(), b)
        core.nav.await("the other's page") { it.pick?.serverId == b }
        pickB()
        onScreen(b, "B")
        assertEquals("no files, no word", listOf("mobile.send_files.left"), said())
    }

    /** A viewer in the app's own task shares: under the page is the app, not another one. */
    @Test
    fun backStaysInTheAppWhereTheShareCameFromItsOwnTask() = runBlocking<Unit> {
        val id = signedIn()
        core.openTarget(id, AppTarget.Room("A"), "A")
        onScreen(id, "A")
        share("x", within = true)
        page()
        core.back(screen())
        assertEquals(Screen.Room(id, "A"), screen())
        assertNull(withTimeoutOrNull(300) { core.leaves.first() })
    }

    @Test
    fun aTextForARoomWhereAMessageIsEdited() = runBlocking<Unit> {
        val id = signedIn()
        val composer = core.composer(OpenRoom(id, "B"))
        composer.type("draft")
        assertTrue(composer.beginEdit("m1", "as sent", "as sent"))
        share("first")
        pickB()
        onScreen(id, "B")
        // Nothing was changed: the edit gives way.
        assertNull(composer.state.await("the text") { "first" in it.text }.editing)
        assertEquals("draft\nfirst", composer.state.value.text)
        assertEquals(emptyList<String>(), said())
        composer.beginEdit("m1", "as sent", "as sent")
        composer.type("changed")
        share("second")
        pickB()
        waitUntil("said") { said() == listOf("mobile.share_in.after_edit") }
        assertEquals("changed", composer.state.value.text)
        composer.cancelEdit()
        assertEquals("draft\nfirst\nsecond", composer.state.value.text)
    }

    // The rooms of the page

    private fun rooms(vararg names: String, loaded: Boolean = true, revision: ULong = 1u): RoomListView {
        val list = snapshot(revision, "", section("channels", *names.map { row(it) }.toTypedArray()), loaded = loaded)
        return RoomListView.of(list, emptySet(), knows = ListRules.knowsRooms(list, false))
    }

    private fun found(vararg rids: String) =
        FindResults(rids.map { FoundRoom(it, RoomKind.Channel, it, it, "https://chat.example.com/avatar/room/$it", true, false, false) }, emptyList(), true, null)

    @Test
    fun thePageWaitsForTheRoomsAndShowsThemWhenTheyCome() = runBlocking<Unit> {
        val id = signedIn()
        val entry = core.entry(id)!!
        entry.viewFlow.value = rooms(loaded = false)
        answer = { found() }
        share("x")
        page()
        val m = core.picker.await("its search") { it != null }!!
        m.search.state.await("answered") { !it.asking }
        fun lines() = PickRules.lines(m.search.state.value, null, m.rooms.value)
        assertFalse(SearchItem.Nothing in lines())
        assertNull(PickRules.outcome(listOf(SearchItem.Asking)))
        answer = { found("B", "C") }
        entry.viewFlow.value = rooms("B", "C", revision = 2u)
        waitUntil("the rooms, unasked") { lines().map { (it as? SearchItem.Found)?.line?.title } == listOf("B", "C") }
        assertEquals(PickRooms.Known, m.rooms.value)
        val calls = asked.size
        // Another order is no change; another room is one, and the rows on screen keep their places.
        answer = { found("C", "D", "B") }
        entry.viewFlow.value = rooms("C", "B", revision = 3u)
        entry.viewFlow.value = rooms("D", "C", "B", revision = 4u)
        val now = m.search.state.await("the new room") { it.results?.rooms?.size == 3 }
        assertEquals(listOf("B", "C", "D"), now.results!!.rooms.map { it.rid })
        assertEquals("find WRITE:", asked.last())
        assertEquals(calls + 1, asked.size)
        // A typed text is asked again too.
        m.type("d")
        m.search.state.await("the answer") { it.text == "d" && !it.asking }
        val typed = asked.size
        entry.viewFlow.value = rooms("D", "C", "B", "E", revision = 5u)
        waitUntil("asked again") { asked.size == typed + 1 && asked.last() == "find WRITE:d" }
    }

    @Test
    fun whatThePageSaysWithoutRooms() {
        val none = FindState("", found())
        assertEquals(listOf(SearchItem.Asking), PickRules.lines(none, null, PickRooms.Asked))
        val offline = PickRooms.Missing(text("mobile.search_all.offline"), retry = false)
        assertEquals(listOf(SearchItem.Missing(offline)), PickRules.lines(none, null, offline))
        assertNull("its own line says it", PickRules.outcome(PickRules.lines(none, null, offline)))
        // The rooms are what the text is asked again with: that a part of the answer is missing is said once they are there.
        val partial = FindState("x", found(), partial = true, canRetry = true)
        assertEquals(listOf(SearchItem.Asking), PickRules.lines(partial, null, PickRooms.Asked))
        assertEquals(listOf(SearchItem.Missing(offline)), PickRules.lines(partial, null, offline))
        assertEquals(listOf(SearchItem.Partial(true)), PickRules.lines(partial, null, PickRooms.Known))
        assertEquals(listOf(SearchItem.Nothing), PickRules.lines(none, null, PickRooms.Known))
        assertEquals(1, PickRules.lines(FindState("", found("B")), null, PickRooms.Known).size)
        for (empty in listOf(RoomListView.EMPTY, rooms(loaded = false))) {
            assertEquals(PickRooms.Asked, known(empty, Connection.Online))
            assertEquals(PickRooms.Asked, known(empty, Connection.Connecting))
            assertEquals(PickRooms.Asked, known(empty, Connection.Offline, phase = AccountPhase.Suspended))
            assertEquals(offline, known(empty, Connection.Offline))
            assertEquals("just lost", PickRooms.Asked, known(empty, Connection.Reconnecting(1u, 1_000u, null)))
            assertEquals(offline.copy(retry = true, nextAtMs = NOW + 4_000), known(empty, Connection.Reconnecting(2u, 4_000u, null)))
            // Between two tries why the last one failed, whichever it was; while one runs, that it runs.
            assertEquals(FAILED.copy(nextAtMs = NOW + 2_000), known(empty, Connection.Reconnecting(1u, 2_000u, ERROR)))
            assertEquals(PickRooms.Asked, known(empty, Connection.Reconnecting(3u, null, ERROR)))
            assertEquals(FAILED, known(empty, Connection.Online, RETRYING))
            assertEquals(PickRooms.Asked, known(empty, Connection.Online, SyncStatus.Loading))
            assertEquals(PickRooms.Asked, known(empty, Connection.Reconnecting(1u, null, null), RETRYING))
            assertEquals(PickRooms.Missing(text("connection.failed", "error" to ErrorText.of(ERROR)), true), known(empty, Connection.Failed(ERROR)))
        }
        assertResolvable(FAILED.why)
        assertEquals("the account has none", PickRooms.Known, known(rooms(), Connection.Offline))
        assertEquals("a saved list", PickRooms.Known, known(rooms("B", loaded = false), Connection.Online, RETRYING))
    }

    private fun known(list: RoomListView, connection: Connection, sync: SyncStatus = SyncStatus.Idle, phase: AccountPhase = AccountPhase.SignedIn) =
        PickRules.known(list, TimedSnapshot(account(connection, sync, phase), NOW))

    private fun account(connection: Connection, sync: SyncStatus, phase: AccountPhase = AccountPhase.SignedIn) =
        AccountSnapshot(1u, "S", phase, connection, sync, null, null, Abilities(false, false, false, false, false), null, Encryption.Off, push = PushState(PushStatus.NO_TOKEN, null))

    /** The load failed over a live connection: the page says so until the next try lasts, and shows the rooms once they are there. */
    @Test
    fun thePageSaysThatTheLoadFailedUntilItIsTriedAgain() = runBlocking<Unit> {
        val list = MutableStateFlow(rooms(loaded = false))
        val account = MutableStateFlow(TimedSnapshot(account(Connection.Online, SyncStatus.Loading), NOW))
        fun state(sync: SyncStatus) {
            account.value = TimedSnapshot(account(Connection.Online, sync), NOW)
        }
        val scope = CoroutineScope(Dispatchers.Default)
        val m = RoomPicker(OpenPick.share("S", listOf("S"), Shared("x", emptyList())), scope, 20, { if (list.value.loaded) found("B") else found() }, {}, list, account)
        // Told a moment after the page: waited for by itself.
        val said = CopyOnWriteArrayList<PickRooms>()
        scope.launch(Dispatchers.Unconfined) { m.rooms.collect { said += it } }
        fun lines() = PickRules.lines(m.search.state.value, null, m.rooms.value)
        try {
            m.start()
            waitUntil("asked") { lines() == listOf(SearchItem.Asking) }
            state(RETRYING)
            waitUntil("it failed") { lines() == listOf(SearchItem.Missing(FAILED)) && said.last() == FAILED }
            assertTrue("the first failure is said", m.says(FAILED))
            // The line and its button stay while a further try runs.
            state(SyncStatus.Loading)
            waitUntil("a further try") { lines() == listOf(SearchItem.Missing(RUNS)) && said.last() == RUNS }
            state(RETRYING)
            waitUntil("it failed too") { said.last() == FAILED }
            assertFalse("nobody asked for that one", m.says(FAILED))
            // A tap is answered at once.
            m.asked()
            assertEquals(listOf(SearchItem.Missing(RUNS)), lines())
            assertFalse("it runs", m.says(RUNS))
            state(SyncStatus.Loading)
            state(RETRYING)
            val answered = FAILED.copy(taps = 1)
            waitUntil("the tap's try failed") { said.last() == answered }
            assertTrue(m.says(answered))
            assertFalse("once", m.says(answered))
            // One that changes nothing does not run for ever.
            m.asked()
            waitUntil("nothing came of it") { said.last() == FAILED.copy(taps = 2) }
            state(SyncStatus.Loading)
            list.value = rooms("B", revision = 2u)
            waitUntil("the rooms, unasked") { lines().singleOrNull() is SearchItem.Found && said.last() == PickRooms.Known }
            val again = answered.copy(nextAtMs = null, runs = true)
            assertEquals(PickRooms.Known, said.last())
            assertTrue("$said", said.drop(1).dropLast(1).all { it is PickRooms.Missing && it.retry })
            assertTrue("$said", said.containsAll(listOf(FAILED, RUNS, answered, again)))
        } finally {
            m.close()
        }
        val page = source("ui/PickRoom.kt")
        assertTrue(page.contains("if (missing.retry && entry != null) RetryButton(core, entry, Modifier.onFocusChanged { onRetry.now = it.hasFocus }.readerStop(stop), onTap = m::asked)"))
        assertTrue(page.contains("LaunchedEffect(m, missing) { if (m.says(missing)) say(why) }"))
        assertFalse(page.contains("liveRegion"))
        // The button goes only as the rooms come.
        assertTrue(page.contains(".focusGoesOn(retry, field = top) { m?.goToField() }"))
        assertTrue(page.contains("FocusGoesAtOnce(retry, onRetry, reader = { top.takeAtOnce(retryStop) }) { m?.goToField() }"))
        assertTrue(page.contains("val take: () -> Unit = { focus.requestFocus() }\n        m?.field = take"))
    }

    @Test
    fun retryNowStaysUntilTheRoomsAreThere() {
        val offline = PickRooms.Missing(PickRules.OFFLINE, retry = false)
        assertEquals(RUNS, PickRules.after(FAILED, PickRooms.Asked, 0))
        assertEquals("without a network", offline.copy(retry = true), PickRules.after(FAILED, offline, 0))
        assertEquals(RUNS.copy(taps = 1), PickRules.after(RUNS.copy(taps = 1), PickRooms.Asked, 2))
        assertEquals(PickRooms.Known, PickRules.after(RUNS, PickRooms.Known, 0))
        assertEquals("there was none", PickRooms.Asked, PickRules.after(offline, PickRooms.Asked, 0))
        assertEquals(PickRooms.Asked, PickRules.after(PickRooms.Asked, PickRooms.Asked, 0))
    }

    /** "Retrying…" never stands alone while nothing runs. */
    @Test
    fun thePageSaysWhenTheNextTryIsDue() {
        assertEquals(text("mobile.connection.next_attempt", "count" to 8), PickRules.detail(FAILED, NOW))
        assertEquals(text("mobile.connection.next_attempt", "count" to 1), PickRules.detail(FAILED, NOW + 7_999))
        assertEquals(PickRules.ASKING, PickRules.detail(FAILED, NOW + 8_000))
        assertEquals(PickRules.ASKING, PickRules.detail(RUNS, NOW))
        assertNull(PickRules.detail(PickRooms.Missing(PickRules.OFFLINE, retry = false), NOW))
        assertResolvable(PickRules.ASKING)
        assertResolvable(PickRules.DETAIL_ROOM)
    }

    /** The title in front of the message is cut by itself. */
    @Test
    fun aTitleThatLostItsEndIsSaid() {
        fun read(text: String?, subject: String) = ShareRules.read({ mapOf(ShareRules.EXTRA_TEXT to text, ShareRules.EXTRA_SUBJECT to subject)[it] }, { null as String? }, { true })
        val long = "a".repeat(ShareRules.MAX_SUBJECT) + "b"
        for (text in listOf("https://example.com", null)) {
            val cut = read(text, long)
            assertTrue(cut.titleCut)
            assertFalse(cut.cut)
            assertEquals(listOf(text("mobile.share_in.title_cut")), ShareRules.notices(cut))
            assertTrue(cut.map { it }.titleCut)
            assertFalse(read(text, long.dropLast(1)).titleCut)
        }
        // The text has it whole, or only its beginning.
        assertFalse(read("so: $long", long).titleCut)
        assertTrue(read(long.dropLast(1) + "c", long).titleCut)
        // A page with a long text and a long title.
        assertEquals(listOf("mobile.share_in.cut", "mobile.share_in.title_cut"), ShareRules.notices(read("x".repeat(ShareRules.MAX_TEXT), long)).map { it.key })
        assertResolvable(text("mobile.share_in.title_cut"))
    }

    /** One of several signed in: the page names it. */
    @Test
    fun theOnlySignedInWorkspaceOfSeveralIsNamed() {
        fun share(vararg ids: String) = OpenPick.share("S", ids.toList(), Shared("x", emptyList()))
        assertTrue(PickRules.onlyWorkspace(share("S"), configured = 2))
        assertFalse(PickRules.onlyWorkspace(share("S"), configured = 1))
        assertFalse("a choice stands there", PickRules.onlyWorkspace(share("S", "T"), configured = 3))
        assertFalse(PickRules.onlyWorkspace(OpenPick.forward(OpenRoom("S", "A"), null, QuoteDraft("m", "a", "b")), configured = 2))
        assertTrue(source("ui/PickRoom.kt").contains("if (PickRules.onlyWorkspace(screen.pick, accounts.size)) item(key = \"account\") { OnlyAccount(core, serverId) }"))
    }

    private companion object {
        const val SECRET = "the-words-another-app-shared"
        val ERROR = ErrorInfo(ErrorKind.Timeout, null)
        val RETRYING = SyncStatus.Retrying(3u, 8_000u, ERROR)
        const val NOW = 5_000L
        val FAILED = PickRooms.Missing(text("mobile.sync.failed", "error" to ErrorText.of(ERROR)), retry = true, nextAtMs = NOW + 8_000)
        val RUNS = FAILED.copy(nextAtMs = null, runs = true)
    }
}
