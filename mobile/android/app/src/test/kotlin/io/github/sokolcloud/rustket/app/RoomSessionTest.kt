package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.Delivery
import io.github.sokolcloud.rustket.ffi.DiscussionDraft
import io.github.sokolcloud.rustket.ffi.DiscussionsPage
import io.github.sokolcloud.rustket.ffi.NewDiscussion
import io.github.sokolcloud.rustket.ffi.RoomsQuery
import io.github.sokolcloud.rustket.ffi.TeamChannelsPage
import io.github.sokolcloud.rustket.ffi.EncryptionBlock
import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.FilesPage
import io.github.sokolcloud.rustket.ffi.FilesQuery
import io.github.sokolcloud.rustket.ffi.ForwardedMessage
import io.github.sokolcloud.rustket.ffi.InviteLink
import io.github.sokolcloud.rustket.ffi.InviteOutcome
import io.github.sokolcloud.rustket.ffi.LinkTarget
import io.github.sokolcloud.rustket.ffi.MemberAction
import io.github.sokolcloud.rustket.ffi.MembersPage
import io.github.sokolcloud.rustket.ffi.MembersQuery
import io.github.sokolcloud.rustket.ffi.MessageListKind
import io.github.sokolcloud.rustket.ffi.RoomDetails
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.MessageAction
import io.github.sokolcloud.rustket.ffi.MessagePlace
import io.github.sokolcloud.rustket.ffi.Reveal
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.RoomClosedReason
import io.github.sokolcloud.rustket.ffi.RoomNotificationsChanges
import io.github.sokolcloud.rustket.ffi.RoomObserver
import io.github.sokolcloud.rustket.ffi.RoomSettings
import io.github.sokolcloud.rustket.ffi.RoomSettingsChanges
import io.github.sokolcloud.rustket.ffi.RoomReading
import io.github.sokolcloud.rustket.ffi.SearchPage
import io.github.sokolcloud.rustket.ffi.SendAvailability
import io.github.sokolcloud.rustket.ffi.StartedDiscussion
import io.github.sokolcloud.rustket.ffi.Suggestions
import io.github.sokolcloud.rustket.ffi.ThreadFilter
import io.github.sokolcloud.rustket.ffi.ThreadListObserver
import io.github.sokolcloud.rustket.ffi.TimelineSnapshot
import io.github.sokolcloud.rustket.ffi.WaitReason
import io.github.sokolcloud.rustket.ffi.UnencryptedReason
import io.github.sokolcloud.rustket.ffi.UploadRow
import io.github.sokolcloud.rustket.ffi.UploadState
import io.github.sokolcloud.rustket.ffi.WhoReacted
import io.github.sokolcloud.rustket.waitUntil
import java.time.ZoneId
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** A room handle that records what the app asks; sends answer when the test says so. */
class FakeRoom : RoomHandle {
    val calls = CopyOnWriteArrayList<String>()
    var sendAnswer: () -> String = { "id" }
    var retryAnswer: CompletableDeferred<Unit>? = null
    var observer: RoomObserver? = null

    /** The timeline as last published ([publish]), as `Room.snapshot()` answers. */
    @Volatile
    var published: TimelineSnapshot? = null

    /** Publishes [t] as the facade does: `snapshot()` answers it, then the observer gets it. */
    fun publish(t: TimelineSnapshot) {
        published = t
        observer!!.onTimeline(t)
    }

    override fun snapshot(): TimelineSnapshot {
        check()
        return published ?: throw FfiException.UnknownRoom()
    }

    override fun setVisible(visible: Boolean) {
        calls += "visible:$visible"
    }

    override fun renewViewing() {
        calls += "renew"
    }

    /** The viewing of each `shown:` call, in order. */
    val viewings = CopyOnWriteArrayList<ULong>()

    override fun messageShown(id: String, viewing: ULong) {
        viewings += viewing
        calls += "shown:$id"
    }

    /** What a page brings (the test publishes it), and what `load_older` answers. */
    var older: () -> Unit = {}
    var olderAnswer = true

    /** The handle was released: every call throws as UniFFI does on a destroyed object. */
    @Volatile
    var released = false

    private fun check() {
        if (released) throw IllegalStateException("released")
    }

    override suspend fun loadOlder(): Boolean {
        calls += "older"
        check()
        older()
        return olderAnswer
    }

    /** Told whether each send and retry asked for encryption only; throws as the facade then does. */
    var goesReadable: (onlyEncrypted: Boolean) -> Unit = {}

    override suspend fun send(
        text: String,
        quoting: List<String>,
        alsoToRoom: Boolean,
        forwarding: List<ForwardedMessage>,
        onlyEncrypted: Boolean,
    ): String {
        calls += (if (quoting.isEmpty()) "send:$text" else "send:$text|quoting:${quoting.joinToString(",")}") +
            (if (alsoToRoom) "|also" else "") +
            (if (forwarding.isEmpty()) "" else "|forwarding:${forwarding.joinToString(",") { "${it.rid}/${it.id}" }}")
        check()
        goesReadable(onlyEncrypted)
        return sendAnswer()
    }

    override suspend fun retrySend(id: String, onlyEncrypted: Boolean) {
        calls += "retry:$id"
        goesReadable(onlyEncrypted)
        retryAnswer?.await()
    }

    /** What `write_unencrypted` waits for before it answers. */
    var agreeAnswer: suspend () -> Unit = {}

    override suspend fun writeUnencrypted(why: UnencryptedReason) {
        calls += "agree:$why"
        agreeAnswer()
    }

    override fun discard(id: String) {
        calls += "discard:$id"
    }

    /** What `mark_read` waits for before it answers (each call). */
    var readAnswer: suspend () -> Unit = {}

    override suspend fun markRead(includeThreads: Boolean) {
        calls += "read:$includeThreads"
        check()
        readAnswer()
    }

    /** The core's draft of the room. */
    @Volatile
    var coreDraft = ""

    /** Holds the answer of [draft] while set. */
    @Volatile
    var draftGate: CompletableDeferred<Unit>? = null

    override suspend fun draft(): String {
        check()
        draftGate?.await()
        return coreDraft
    }

    /** Every text the app set as the core's draft, in order. */
    val drafts = CopyOnWriteArrayList<String>()

    override fun setDraft(text: String) {
        coreDraft = text
        drafts += text
    }

    /** What `recover_thread` answers (may throw); [coreDraft] gets it in front, as in the facade. Each call is recorded. */
    var recoverAnswer: suspend (String?) -> String? = { it }

    /** Holds the answer of [recoverThread], whose text the core has by then, while set. */
    @Volatile
    var recoverGate: CompletableDeferred<Unit>? = null

    override suspend fun recoverThread(tmid: String, draft: String?, restored: Boolean): String? {
        calls += "recover:$tmid|$draft" + if (restored) "|restored" else ""
        check()
        val text = recoverAnswer(draft)?.takeIf { it.isNotEmpty() }
        if (text != null) coreDraft = if (coreDraft.isEmpty()) text else "$text\n$coreDraft"
        recoverGate?.await()
        return text
    }

    /** What `send_file` answers (may throw); every call is recorded as "file:<name>|<text>". */
    var fileAnswer: suspend (String, String?) -> String = { name, _ -> "up-$name" }
    var uploadAnswer: suspend (String) -> Unit = {}

    override suspend fun sendFile(path: String, name: String, mime: String?, text: String?, sides: Pair<Int, Int>?, readable: Boolean): String {
        calls += "file:$name|$text" + sides?.let { "|${it.first}x${it.second}" }.orEmpty() + if (readable) "|readable" else ""
        check()
        // As the facade: the row is published before the id is answered.
        return fileAnswer(name, text).also { id -> uploads = uploads + UploadRow(id, name, 0u, 0u, UploadState.Waiting) }
    }

    override suspend fun cancelUpload(id: String) {
        calls += "cancel upload:$id"
        check()
        uploadAnswer(id)
    }

    override suspend fun retryUpload(id: String) {
        calls += "retry upload:$id"
        check()
        uploadAnswer(id)
    }

    override fun discardUpload(id: String) {
        calls += "discard upload:$id"
    }

    /** The uploads as last published ([publishUploads]), as `Room.uploads()` answers. */
    @Volatile
    var uploads: List<UploadRow> = emptyList()

    /** Publishes [list] as the facade does: `uploads()` answers it, then the observer gets it. */
    fun publishUploads(list: List<UploadRow>) {
        uploads = list
        observer!!.onUploads(list)
    }

    override fun uploadIds(): List<String> = uploads.map { it.id }

    /** The room's id, as `Room.rid` answers. */
    var roomId = "R"

    override fun rid(): String = roomId

    /** What `join` does (each call; may throw); every call is recorded as "join:<code or ->". */
    var joinAnswer: suspend (String?) -> Unit = {}

    override suspend fun join(code: String?) {
        calls += "join:" + (if (code == null) "-" else "code")
        check()
        joinAnswer(code)
    }

    /** What `details` answers (each call; may throw or wait); every call is recorded as "details". */
    var detailsAnswer: suspend () -> RoomDetails = { roomDetails() }

    override suspend fun details(): RoomDetails {
        calls += "details"
        check()
        return detailsAnswer()
    }

    /** What `message_list` answers; every call is recorded as "list:<kind>|<offset>". */
    var listAnswer: suspend (MessageListKind, UInt) -> SearchPage = { _, _ -> SearchPage(emptyList(), null) }

    override suspend fun messageList(kind: MessageListKind, offset: UInt): SearchPage {
        calls += "list:$kind|$offset"
        check()
        return listAnswer(kind, offset)
    }

    /** What `files` answers; every call is recorded as "files:<kind>|<offset>" (never the text). */
    var filesAnswer: suspend (FilesQuery) -> FilesPage = { FilesPage(emptyList(), null) }

    override suspend fun files(query: FilesQuery): FilesPage {
        calls += "files:${query.kind}|${query.offset}"
        check()
        return filesAnswer(query)
    }

    /** What `members` answers; every call is recorded as "members:<offset>". */
    var membersAnswer: suspend (MembersQuery) -> MembersPage = { MembersPage(emptyList(), 0u, null) }

    override suspend fun members(query: MembersQuery): MembersPage {
        calls += "members:${query.offset}"
        check()
        return membersAnswer(query)
    }

    /** What the discussions' and the team's lists answer; recorded as "discussions:<offset>", "channels:<offset>". */
    var discussionsAnswer: suspend (RoomsQuery) -> DiscussionsPage = { DiscussionsPage(emptyList(), 0u, null) }
    var channelsAnswer: suspend (RoomsQuery) -> TeamChannelsPage = { TeamChannelsPage(emptyList(), 0u, null) }

    override suspend fun discussions(query: RoomsQuery): DiscussionsPage {
        calls += "discussions:${query.offset}"
        check()
        return discussionsAnswer(query)
    }

    override suspend fun teamChannels(query: RoomsQuery): TeamChannelsPage {
        calls += "channels:${query.offset}"
        check()
        return channelsAnswer(query)
    }

    /** What a new discussion's form starts with and what makes it; recorded as "draft:<message>", "start". */
    var draftAnswer: suspend (String?) -> DiscussionDraft = { discussionDraft() }
    var startAnswer: suspend (NewDiscussion) -> StartedDiscussion = { StartedDiscussion("D", null, emptyList()) }

    override suspend fun discussionDraft(id: String?): DiscussionDraft {
        calls += "draft:$id"
        check()
        return draftAnswer(id)
    }

    override suspend fun createDiscussion(new: NewDiscussion): StartedDiscussion {
        calls += "start"
        check()
        return startAnswer(new)
    }

    /** What the room's actions do (each call; may throw or wait); recorded as "favorite:<on>", "hide", "leave". */
    var actionAnswer: suspend (String) -> Unit = {}

    override suspend fun setFavorite(on: Boolean) {
        calls += "favorite:$on"
        check()
        actionAnswer("favorite:$on")
    }

    /** What a save of the notification settings does (each call; may throw or wait); recorded as "notify". */
    var notifyAnswer: suspend (RoomNotificationsChanges) -> Unit = {}

    override suspend fun saveNotifications(changes: RoomNotificationsChanges) {
        calls += "notify"
        check()
        notifyAnswer(changes)
    }

    override suspend fun hide() {
        calls += "hide"
        check()
        actionAnswer("hide")
    }

    override suspend fun leave() {
        calls += "leave"
        check()
        actionAnswer("leave")
    }

    /** What `quote_target` answers; every call is recorded as "quote target:<id>|<quoted>". */
    var quoteTargetAnswer: suspend (String, String) -> LinkTarget? = { _, _ -> null }

    override suspend fun quoteTarget(id: String, quotedId: String): LinkTarget? {
        calls += "quote target:$id|$quotedId"
        check()
        return quoteTargetAnswer(id, quotedId)
    }

    /** What `detach` does before it returns (on the caller's thread). */
    @Volatile
    var detachAnswer: () -> Unit = {}

    override fun detach() {
        calls += "detach"
        detachAnswer()
    }

    /** What `reveal` answers (each call; may throw or wait); every call is recorded as "reveal:<id>|<ts or ->". */
    var revealAnswer: suspend (String, Long?) -> Reveal = { _, _ -> Reveal.SHOWN }

    override suspend fun reveal(id: String, tsMs: Long?): Reveal {
        calls += "reveal:$id|${tsMs ?: "-"}"
        check()
        return revealAnswer(id, tsMs)
    }

    /** What `locate` answers (each call; may throw or wait); every call is recorded as "locate:<id>". */
    var locateAnswer: suspend (String) -> MessagePlace = { MessagePlace(null, 1) }

    override suspend fun locate(id: String): MessagePlace {
        calls += "locate:$id"
        check()
        return locateAnswer(id)
    }

    /** What `search` answers (each call; may throw or wait); every call is recorded as "search:<text>|<offset>". */
    var searchAnswer: suspend (String, UInt) -> SearchPage = { _, _ -> SearchPage(emptyList(), null) }

    override suspend fun search(text: String, offset: UInt): SearchPage {
        calls += "search:$text|$offset"
        check()
        return searchAnswer(text, offset)
    }

    /** What `thread_list` answers (may throw); every call is recorded. */
    var threadListAnswer: suspend (ThreadFilter, String, ThreadListObserver) -> ThreadListHandle = { _, _, _ -> throw FfiException.UnknownRoom() }

    override suspend fun threadList(filter: ThreadFilter, text: String, observer: ThreadListObserver): ThreadListHandle {
        calls += "threads:$filter|$text"
        check()
        return threadListAnswer(filter, text, observer)
    }

    /** What `follow_thread` waits for before it answers (each call; may throw). */
    var followAnswer: suspend (String, Boolean) -> Unit = { _, _ -> }

    override suspend fun followThread(id: String, follow: Boolean) {
        calls += "follow:$id|$follow"
        check()
        followAnswer(id, follow)
    }

    /** What pinning, starring, "mark unread" and forwarding do (each call; may throw or wait), with the call as recorded. */
    var markAnswer: suspend (String) -> Unit = {}

    private suspend fun mark(call: String) {
        calls += call
        check()
        markAnswer(call)
    }

    override suspend fun pinMessage(id: String, pin: Boolean) = mark("pin:$id|$pin")

    override suspend fun starMessage(id: String, star: Boolean) = mark("star:$id|$star")

    override suspend fun markUnread(id: String) = mark("unread:$id")

    override suspend fun forwardMessage(id: String) = mark("forward:$id")

    /** What the message actions answer (each may throw); every call is recorded. */
    var actionsAnswer: suspend (String) -> List<MessageAction> = { MessageAction.entries }
    var reactAnswer: suspend (String, String, Boolean) -> Unit = { _, _, _ -> }
    var whoAnswer: suspend (String) -> WhoReacted = { WhoReacted(emptyList(), 0u) }
    var linkAnswer: suspend (String) -> String = { "https://chat.example.com/channel/room?msg=$it" }
    var sourceAnswer: suspend (String) -> String = { "source $it" }
    var editAnswer: suspend (String, String) -> Unit = { _, _ -> }
    var deleteAnswer: suspend (String) -> Unit = {}

    override suspend fun messageActions(id: String): List<MessageAction> {
        calls += "actions:$id"
        check()
        return actionsAnswer(id)
    }

    override suspend fun react(id: String, reaction: String, on: Boolean) {
        calls += "react:$id|$reaction|$on"
        check()
        reactAnswer(id, reaction, on)
    }

    override suspend fun whoReacted(id: String): WhoReacted {
        calls += "who:$id"
        check()
        return whoAnswer(id)
    }

    override suspend fun messageLink(id: String): String {
        calls += "link:$id"
        check()
        return linkAnswer(id)
    }

    override suspend fun editSource(id: String): String {
        calls += "source:$id"
        check()
        return sourceAnswer(id)
    }

    /** What each [edit] was to replace. */
    val bases = CopyOnWriteArrayList<String?>()

    override suspend fun edit(id: String, text: String, base: String?) {
        bases += base
        calls += "edit:$id|$text"
        check()
        editAnswer(id, text)
        calls += "edit answered:$id|$text"
    }

    override suspend fun deleteMessage(id: String) {
        calls += "delete:$id"
        check()
        deleteAnswer(id)
    }

    /** What `suggest` answers (each call, by its text, cursor and pass). */
    var suggestAnswer: suspend (text: String, cursor: Int, askServer: Boolean) -> Suggestions? = { _, _, _ -> null }

    override suspend fun suggest(text: String, cursor: Int, askServer: Boolean): Suggestions? {
        calls += "suggest:$text|$cursor|$askServer"
        check()
        return suggestAnswer(text, cursor, askServer)
    }

    /** What `run_command` does before it answers (each call). */
    var commandAnswer: suspend (String) -> Unit = {}

    override suspend fun runCommand(text: String) {
        calls += "command:$text"
        check()
        commandAnswer(text)
        calls += "command answered:$text"
    }

    /** What `member_action` does (each call; may throw or wait); recorded as "member:<action>|<user id>|<user name>", then "member answered:<action>". */
    var memberAnswer: suspend (MemberAction) -> Unit = {}

    override suspend fun memberAction(userId: String, username: String, action: MemberAction) {
        calls += "member:$action|$userId|$username"
        check()
        memberAnswer(action)
        calls += "member answered:$action"
    }

    /** What a report answers (each call; may throw or wait); recorded as "report:<message id>" or "report author:<message id>", never the description. */
    var reportAnswer: suspend (String) -> Unit = {}

    override suspend fun reportMessage(id: String, description: String) {
        calls += "report:$id"
        check()
        reportAnswer(id)
    }

    override suspend fun reportAuthor(id: String, description: String) {
        calls += "report author:$id"
        check()
        reportAnswer(id)
    }

    /** What `invite` answers (each call; may throw or wait); recorded as "invite:<names>". */
    var inviteAnswer: suspend (List<String>) -> InviteOutcome = { InviteOutcome(it, emptyList(), null) }

    override suspend fun invite(usernames: List<String>): InviteOutcome {
        calls += "invite:${usernames.joinToString(",")}"
        check()
        return inviteAnswer(usernames)
    }

    /** What `invite_link` answers (each call; may throw or wait); recorded as "invite link". */
    var inviteLinkAnswer: suspend () -> InviteLink = { throw FfiException.Refused(Refusal.NOT_ALLOWED) }

    override suspend fun inviteLink(): InviteLink {
        calls += "invite link"
        check()
        return inviteLinkAnswer()
    }

    /** What `settings` answers (each call; may throw or wait); recorded as "settings". */
    var settingsAnswer: suspend () -> RoomSettings = { roomSettings() }

    override suspend fun settings(): RoomSettings {
        calls += "settings"
        check()
        return settingsAnswer()
    }

    /** Every `save_settings` call's changes, in order. */
    val saved = CopyOnWriteArrayList<RoomSettingsChanges>()

    /** What `save_settings` does (each call; may throw or wait); recorded as "save settings", then "save answered". */
    var saveAnswer: suspend (RoomSettingsChanges) -> Unit = {}

    override suspend fun saveSettings(changes: RoomSettingsChanges) {
        calls += "save settings"
        saved += changes
        check()
        saveAnswer(changes)
        calls += "save answered"
    }

    override suspend fun setArchived(archived: Boolean) {
        calls += "archived:$archived"
        check()
        actionAnswer("archived:$archived")
    }

    override suspend fun setEncrypted(on: Boolean) {
        calls += "encrypted:$on"
        check()
        actionAnswer("encrypted:$on")
    }

    override suspend fun resetEncryptionKey() {
        calls += "reset room key"
        check()
        actionAnswer("reset room key")
    }

    override suspend fun delete() {
        calls += "delete room"
        check()
        actionAnswer("delete room")
    }
}

/** The open room: one handle, its visibility, its reports, sending, a failed row's actions. */
class RoomSessionTest {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val posted = CopyOnWriteArrayList<LocalizedText>()
    private val room = FakeRoom()

    @After
    fun stop() = scope.cancel()

    private fun session(
        ready: suspend () -> Boolean = { true },
        composer: Composer = Composer(),
        draftPauseMs: Long = 10,
        open: suspend (RoomObserver) -> RoomHandle = {
            room.observer = it
            room
        },
    ): RoomSession {
        val s = RoomSession(
            OpenRoom("S", "R"),
            CoroutineScope(scope.coroutineContext + SupervisorJob()),
            scope,
            open,
            { ZoneId.of("UTC") },
            { posted += it },
            {},
            composer,
            draftPauseMs,
        )
        s.start(ready)
        return s
    }

    private fun opened(): RoomSession = session().also { s ->
        runBlocking { s.phase.await("open") { it == RoomPhase.Open } }
    }

    @Test
    fun theUploadsOfTheHandleAreAFlowBesideTheTimeline() {
        val s = opened()
        assertNull(s.uploads.value)
        val row = UploadRow("u1", "a.png", 10u, 0u, UploadState.Waiting)
        room.observer!!.onUploads(listOf(row))
        assertEquals(listOf(row), s.uploads.value)
        // A handle that closes gets an empty list first.
        room.observer!!.onUploads(emptyList())
        assertEquals(emptyList<UploadRow>(), s.uploads.value)
    }

    @Test
    fun theRoomIsVisibleOnlyWhileOnScreenAndOpenAndReportsGoOnlyThen() = runBlocking<Unit> {
        val gate = CompletableDeferred<Unit>()
        val s = session(ready = { gate.await(); true })
        // On screen before the handle exists: nothing yet.
        s.screen(true)
        s.layout(listOf(OnScreen("a", false)), 1u, 1u)
        assertTrue(room.calls.isEmpty())
        gate.complete(Unit)
        s.phase.await("open") { it == RoomPhase.Open }
        room.publish(timeline(message("a", 1), message("b", 2), message("c", 3)))
        s.view.await("view") { it.messages == 3 }
        // Opened: visible; a layout from before it is not reported.
        assertEquals(listOf("visible:true"), room.calls.toList())
        s.layout(listOf(OnScreen("a", false)), 1u, 1u)
        s.layout(listOf(OnScreen("a", false), OnScreen("b", false)), 1u, 1u)
        assertEquals(listOf("visible:true", "shown:a", "shown:b"), room.calls.toList())
        // Paused (background, screen off, another screen): hidden at once, nothing reported.
        s.screen(false)
        s.layout(listOf(OnScreen("c", false)), 1u, 1u)
        assertEquals(listOf("visible:true", "shown:a", "shown:b", "visible:false"), room.calls.toList())
        assertFalse(s.visible.value)
        // Back: visible again; the facade's snapshot of the new viewing brings the rows on screen
        // again, also the ones reported before.
        s.screen(true)
        assertEquals(listOf("visible:true"), room.calls.drop(4))
        room.publish(timeline(message("a", 1), message("b", 2), message("c", 3), viewing = 2u))
        s.view.await("the new viewing") { it.viewing == 2uL }
        s.layout(listOf(OnScreen("b", false), OnScreen("c", false)), 1u, 2u)
        assertEquals(listOf("visible:true", "shown:b", "shown:c"), room.calls.drop(4))
        assertEquals(listOf<ULong>(1u, 1u, 2u, 2u), room.viewings.toList())
        // A layout of a list drawn from another timeline is no report.
        s.layout(listOf(OnScreen("x", false)), 7u, 2u)
        assertFalse("shown:x" in room.calls)
        // Closed: detached once, nothing afterwards.
        s.close()
        s.close()
        s.screen(true)
        s.layout(listOf(OnScreen("d", false)), 1u, 1u)
        s.discard("m")
        assertEquals(1, room.calls.count { it == "detach" })
        assertEquals("detach", room.calls.last())
    }

    @Test
    fun anAppMadeJumpStartsANewViewingWithTheRowsWhereItLanded() = runBlocking<Unit> {
        val s = opened()
        s.screen(true)
        room.publish(timeline(*(1..10).map { message("r$it", it.toLong()) }.toTypedArray()))
        s.view.await("view") { it.messages == 10 }
        s.layout(listOf(OnScreen("r1", false), OnScreen("r2", false)), 1u, 1u)
        room.calls.clear()
        // "To the latest": what the list lays out while it moves is no report; the rows passed
        // over (r3 to r8) must not lie between rows of one viewing.
        s.beginJump()
        s.layout(listOf(OnScreen("r5", false)), 1u, 1u)
        val landed = listOf(OnScreen("r9", false), OnScreen("r10", false))
        s.endJump(landed, 1u)
        // The facade's viewing is a new one now: a report under the old number would be lost.
        assertEquals(listOf("visible:false", "visible:true"), room.calls.toList())
        room.publish(timeline(*(1..10).map { message("r$it", it.toLong()) }.toTypedArray(), viewing = 2u))
        s.view.await("the new viewing") { it.viewing == 2uL }
        s.layout(landed, 1u, 2u)
        assertEquals(listOf("shown:r9", "shown:r10"), room.calls.drop(2))
        assertEquals(listOf<ULong>(2u, 2u), room.viewings.takeLast(2))
        // Hidden meanwhile: no visibility call, nothing reported.
        s.screen(false)
        room.calls.clear()
        s.beginJump()
        s.endJump(listOf(OnScreen("r1", false)), 1u)
        assertTrue(room.calls.isEmpty())
    }

    @Test
    fun theTopAsksForOlderMessagesOncePerReachJudgedOnTheDrawnTimeline() = runBlocking<Unit> {
        val s = opened()
        val page = timeline(message("a", 1), message("b", 2), more = true)
        s.pageIfNeeded(true, page)
        s.pageIfNeeded(true, page)
        s.pageIfNeeded(true, page)
        waitUntil("asked") { "older" in room.calls }
        // A page that arrived but is not drawn: the drawn top is the same reach.
        s.pageIfNeeded(true, page)
        // Loading, failed, or the start: nothing.
        s.pageIfNeeded(true, timeline(message("0", 0), message("a", 1), more = true, loading = true))
        s.pageIfNeeded(true, timeline(message("0", 0), message("a", 1), more = true, error = ErrorInfo(ErrorKind.Network, null)))
        s.pageIfNeeded(true, timeline(message("0", 0), message("a", 1)))
        s.pageIfNeeded(false, timeline(message("-1", -1), message("a", 1), more = true))
        Thread.sleep(100)
        assertEquals(1, room.calls.count { it == "older" })
        // The page drawn with the top still on screen: the next reach.
        s.pageIfNeeded(true, timeline(message("-2", -2), message("a", 1), more = true))
        waitUntil("asked again") { room.calls.count { it == "older" } == 2 }
    }

    @Test
    fun aRoomClosedWhileOpeningIsDetachedAtOnce() = runBlocking<Unit> {
        val gate = CompletableDeferred<Unit>()
        val entered = CompletableDeferred<Unit>()
        val s = session(open = {
            entered.complete(Unit)
            gate.await()
            room.observer = it
            room
        })
        s.screen(true)
        entered.await()
        s.close()
        gate.complete(Unit)
        waitUntil("detached") { "detach" in room.calls }
        assertFalse("visible:true" in room.calls)
    }

    @Test
    fun aRoomTheFacadeEndsOrCannotOpenSaysWhy() = runBlocking<Unit> {
        val s = opened()
        room.observer!!.onClosed(RoomClosedReason.GONE)
        assertEquals(RoomPhase.Closed(text("mobile.room.closed_gone")), s.phase.await("closed") { it is RoomPhase.Closed })
        val failed = session(open = { throw FfiException.UnknownRoom() })
        assertEquals(RoomPhase.Closed(text("mobile.room.closed_gone")), failed.phase.await("closed") { it is RoomPhase.Closed })
        val other = session(open = { throw FfiException.Network("x") })
        val why = (other.phase.await("closed") { it is RoomPhase.Closed } as RoomPhase.Closed).why
        assertEquals("mobile.room.open_failed", why.key)
        listOf(why, text("mobile.room.closed_gone"), text("mobile.room.closed_signed_out")).forEach(::assertResolvable)
    }

    @Test
    fun aSendTakesTheTextOnceAndARefusalKeepsIt() = runBlocking<Unit> {
        val s = opened()
        val c = Composer()
        c.type("  hello  ")
        val answer = CompletableDeferred<Unit>()
        room.sendAnswer = { runBlocking { answer.await() }; "id" }
        s.send(c, SendAvailability.Allowed)
        // The field empties at once and stays editable; a second tap while the first is under way does nothing.
        assertEquals("", c.state.value.text)
        assertTrue(c.state.value.sending)
        c.type("next")
        s.send(c, SendAvailability.Allowed)
        answer.complete(Unit)
        c.state.await("sent") { !it.sending }
        assertEquals(listOf("send:hello"), room.calls.filter { it.startsWith("send") })
        assertEquals("what was typed during the send stays", "next", c.state.value.text)
        // The own message is shown: the list goes to the bottom.
        assertEquals(ScrollTarget.Bottom, s.scroll.await("to the bottom") { it != null }?.target)
        // Refused (too long): the text comes back, with the limit, in front of what was typed since.
        c.type("long text")
        val refuse = CompletableDeferred<Unit>()
        room.sendAnswer = { runBlocking { refuse.await() }; throw FfiException.MessageTooLong(5000u) }
        s.send(c, SendAvailability.Allowed)
        c.type("more")
        refuse.complete(Unit)
        val refused = c.state.await("refused") { !it.sending && it.error != null }
        assertEquals("long text\nmore", refused.text)
        assertEquals(text("room_composer.too_long", "count" to 5000L), refused.error)
        // Typing again clears the reason.
        c.type("long tex")
        assertNull(c.state.value.error)
    }

    /** An own file, taken by the facade, shows the end of the list as an own text does; nothing else of an upload does. */
    @Test
    fun anOwnFileGoesToTheBottomOnceWhenItsRowAppears() = runBlocking<Unit> {
        val copies = java.nio.file.Files.createTempDirectory("copies").toFile()
        for (thread in listOf(null, OpenThread("S", "R", "t1"))) {
            val s = RoomSession(
                OpenRoom("S", "R"),
                CoroutineScope(scope.coroutineContext + SupervisorJob()),
                scope,
                { room.also { r -> r.observer = it } },
                { ZoneId.of("UTC") },
                { posted += it },
                {},
                thread = thread,
                stage = { item, max, active -> Staging.stage(copies, item, max, { null }, active) },
            )
            s.start { true }
            s.phase.await("open") { it == RoomPhase.Open }
            val file = object : PickedItem {
                override fun describe() = PickedMeta("a.pdf", "application/pdf", 3)

                override fun open() = ByteArray(3).inputStream()
            }
            s.sheet.add(listOf(file), null)
            s.sheet.state.await("staged") { st -> st.items.singleOrNull()?.copying == false }
            // Refused: no row, the list stays.
            room.fileAnswer = { _, _ -> throw FfiException.Refused(Refusal.FILE_EMPTY) }
            s.sheet.send()
            s.sheet.state.await("refused") { !it.sending && it.items.singleOrNull()?.problem != null }
            assertNull(s.scroll.value)
            room.fileAnswer = { _, _ -> "u1" }
            s.sheet.send()
            s.sheet.state.await("taken") { !it.open }
            val asked = s.scroll.await("to the bottom") { it != null }
            assertEquals(ScrollTarget.Bottom, asked?.target)
            // It fails, is tried again and ends; somebody else's message comes: the list is where the user left it.
            val row = UploadRow("u1", "a.pdf", 3u, 0u, UploadState.Waiting)
            room.observer!!.onUploads(listOf(row))
            s.retryUpload("u1")
            s.uploadTries.await("tried") { it["u1"] == 1 }
            room.observer!!.onUploads(emptyList())
            room.observer!!.onTimeline(timeline(message("x", 1)))
            s.timeline.await("the message") { t -> t?.rows?.any { it.id == "x" } == true }
            // A window in which nothing may ask again.
            repeat(30) {
                assertTrue(asked === s.scroll.value)
                delay(10)
            }
            s.close()
        }
        copies.deleteRecursively()
    }

    @Test
    fun aSendOnAReleasedHandleGivesTheTextBack() = runBlocking<Unit> {
        val s = opened()
        val c = Composer()
        c.type("hello")
        // The room was left (its handle released) between the tap and the call.
        room.released = true
        s.send(c, SendAvailability.Allowed)
        val back = c.state.await("given back") { !it.sending }
        assertEquals("hello", back.text)
        assertEquals(text("room_timeline.not_sent"), back.error)
        // "Mark read" on it: nothing breaks, nothing is said.
        s.markRead()
        waitUntil("asked") { "read:false" in room.calls }
        assertTrue(posted.isEmpty())
    }

    @Test
    fun aFailedRowIsRetriedOnceAtATimeAndCanBeDiscarded() = runBlocking<Unit> {
        val s = opened()
        val answer = CompletableDeferred<Unit>()
        room.retryAnswer = answer
        s.retrySend("m1")
        s.retrySend("m1")
        waitUntil("retry asked") { "retry:m1" in room.calls }
        assertEquals(setOf("m1"), s.retrying.value)
        answer.complete(Unit)
        s.retrying.await("retry answered") { it.isEmpty() }
        assertEquals(1, room.calls.count { it == "retry:m1" })
        s.discard("m2")
        assertTrue("discard:m2" in room.calls)
        // A retry refused because the row went out meanwhile says nothing; one still failed says why.
        room.retryAnswer = null
        room.publish(timeline(message("m3", 1), message("m4", 2, delivery = Delivery.Failed(ErrorInfo(ErrorKind.Network, null)))))
        s.view.await("rows") { it.messages == 2 }
        val refusing = object : RoomHandle by room {
            override suspend fun retrySend(id: String, onlyEncrypted: Boolean) {
                throw FfiException.Refused(Refusal.ROOM_NOT_WRITABLE)
            }
        }
        val t = session(open = { room.observer = it; refusing })
        t.phase.await("open") { it == RoomPhase.Open }
        room.publish(timeline(message("m3", 1), message("m4", 2, delivery = Delivery.Failed(ErrorInfo(ErrorKind.Network, null)))))
        t.view.await("rows") { it.messages == 2 }
        t.retrySend("m3")
        t.retrying.await("answered") { it.isEmpty() }
        assertTrue(posted.isEmpty())
        t.retrySend("m4")
        waitUntil("said") { posted.size == 1 }
        // The header allows sending: the refusal's own sentence.
        assertEquals(text("mobile.refusal.room_not_writable"), posted.single())
    }

    @Test
    fun markReadLeavesThreads() = runBlocking<Unit> {
        val s = opened()
        s.markRead()
        // As the desktop's bar: without threads, which the phone cannot show. The bar goes when
        // the facade says the room waits for nothing (`reading`), not by a memory of the app.
        waitUntil("marked") { "read:false" in room.calls }
    }

    @Test
    fun theJumpLoadsOlderPagesUntilTheFirstUnreadIsLoaded() = runBlocking<Unit> {
        val s = opened()
        // Only the user's own row before the divider: the first unread may be older (row (b)).
        room.publish(
            timeline(message("mine", 2, me = true), message("u", 3), divider = "u", more = true, reading = RoomReading.OLDER_MESSAGES),
        )
        s.view.await("view") { it.messages == 2 }
        // The page is published before `load_older` returns (`snapshot()` has it) and reaches
        // the observer only afterwards.
        room.older = {
            val page = timeline(
                message("o", 1), message("mine", 2, me = true), message("u", 3),
                divider = "u",
                more = true,
                reading = RoomReading.FIRST_UNREAD,
                firstUnread = "u",
            )
            room.published = page
            Thread {
                Thread.sleep(200)
                room.observer!!.onTimeline(page)
            }.start()
        }
        s.jumpToFirstUnread()
        val request = s.scroll.await("scroll") { it != null }
        assertEquals(ScrollTarget.Row("u"), request?.target)
        assertEquals(1, room.calls.count { it == "older" })
        s.scrolled(request!!)
        assertNull(s.scroll.value)
        assertEquals("u", s.highlight.value)
    }

    @Test
    fun aJumpWhosePageNeverComesStopsWithoutLooping() = runBlocking<Unit> {
        val s = opened()
        room.publish(
            timeline(message("mine", 2, me = true), message("u", 3), divider = "u", more = true, reading = RoomReading.OLDER_MESSAGES),
        )
        s.view.await("view") { it.messages == 2 }
        // `false`: nothing loaded (a page loading elsewhere, which never ends here).
        room.olderAnswer = false
        s.jumpToFirstUnread()
        waitUntil("asked") { "older" in room.calls }
        Thread.sleep(2_500)
        assertEquals(1, room.calls.count { it == "older" })
        assertNull(s.scroll.value)
        // It says so, and the loading line goes.
        waitUntil("said") { posted.toList() == listOf(text("room_timeline.history_failed")) }
        s.revealing.await("ended") { !it }
    }

    @Test
    fun aJumpShowsThatItLoadsAndSaysWhyItGoesNowhere() = runBlocking<Unit> {
        val s = opened()
        val waiting = timeline(message("u", 3), more = true, reading = RoomReading.OLDER_MESSAGES)
        room.publish(waiting)
        s.view.await("view") { it.messages == 1 }
        // A page that fails.
        val gate = java.util.concurrent.CountDownLatch(1)
        room.older = {
            gate.await()
            throw FfiException.NotConnected()
        }
        s.jumpToFirstUnread()
        s.revealing.await("the loading line") { it }
        gate.countDown()
        waitUntil("said") { posted.toList() == listOf(text("room_timeline.history_failed")) }
        s.revealing.await("ended") { !it }
        // Every page allowed, and still none with the row.
        posted.clear()
        room.older = {}
        s.jumpToFirstUnread()
        waitUntil("the limit") { posted.toList() == listOf(text("room_timeline.jump_not_loaded")) }
        assertEquals(1 + JumpRules.MAX_PAGES, room.calls.count { it == "older" })
        s.revealing.await("ended") { !it }
        // The user takes the list: it stops in silence, and the line goes at once.
        posted.clear()
        val held = java.util.concurrent.CountDownLatch(1)
        room.older = { held.await() }
        s.jumpToFirstUnread()
        s.revealing.await("again") { it }
        // The line comes first: a jump cancelled before its page is asked for never asks.
        waitUntil("asked") { room.calls.count { it == "older" } == 2 + JumpRules.MAX_PAGES }
        s.hidden()
        assertFalse(s.revealing.value)
        // The page comes all the same, or fails: no further one is asked for, and nothing is said.
        held.countDown()
        Thread.sleep(200)
        assertEquals(2 + JumpRules.MAX_PAGES, room.calls.count { it == "older" })
        assertNull(s.scroll.value)
        assertTrue(posted.isEmpty())
        val failing = java.util.concurrent.CountDownLatch(1)
        room.older = {
            failing.await()
            throw FfiException.NotConnected()
        }
        s.jumpToFirstUnread()
        waitUntil("asked again") { room.calls.count { it == "older" } == 3 + JumpRules.MAX_PAGES }
        s.hidden()
        failing.countDown()
        Thread.sleep(200)
        assertTrue(posted.isEmpty())
    }

    @Test
    fun aJumpsFailedPageIsNotSaidBesideTheListsOwnLine() = runBlocking<Unit> {
        val s = opened()
        val waiting = timeline(message("u", 3), more = true, reading = RoomReading.OLDER_MESSAGES)
        room.publish(waiting)
        s.view.await("view") { it.messages == 1 }
        val failed = waiting.copy(historyError = ErrorInfo(ErrorKind.NotConnected, null))
        room.older = {
            room.published = failed
            throw FfiException.NotConnected()
        }
        // The list's top line, which will show the failure, is on screen.
        s.pageIfNeeded(topVisible = true, drawn = null)
        s.jumpToFirstUnread()
        waitUntil("asked") { room.calls.count { it == "older" } == 1 }
        s.revealing.await("ended") { !it }
        assertTrue(posted.toString(), posted.isEmpty())
        // On screen, but it shows no failure (none was published).
        room.older = {
            room.published = waiting
            throw FfiException.NotConnected()
        }
        s.jumpToFirstUnread()
        waitUntil("said") { posted.toList() == listOf(text("room_timeline.history_failed")) }
        s.revealing.await("ended") { !it }
        // Scrolled away, then a list that is gone.
        for (away in listOf({ s.pageIfNeeded(topVisible = false, drawn = null) }, { s.pageIfNeeded(topVisible = true, drawn = null); s.layoutGone() })) {
            posted.clear()
            room.older = {
                room.published = failed
                throw FfiException.NotConnected()
            }
            away()
            s.jumpToFirstUnread()
            waitUntil("said") { posted.toList() == listOf(text("room_timeline.history_failed")) }
            s.revealing.await("ended") { !it }
        }
    }

    @Test
    fun theOldestRowAJumpWentToIsReadOutButNotMarked() = runBlocking<Unit> {
        val s = opened()
        room.publish(timeline(message("a", 1), message("b", 2), reading = RoomReading.OLDER_MESSAGES))
        s.view.await("view") { it.messages == 2 }
        s.jumpToFirstUnread()
        val request = s.scroll.await("scroll") { it != null }!!
        assertEquals(ScrollTarget.Oldest, request.target)
        s.scrolled(request)
        assertEquals("a", s.reached.value)
        assertNull(s.highlight.value)
        assertTrue(s.takeAnnouncement("a"))
        assertFalse(s.takeAnnouncement("a"))
        s.reached.await("over") { it == null }
    }

    @Test
    fun aRetryTheFacadeTookTellsFromWhenAFailureIsNew() = runBlocking<Unit> {
        val s = opened()
        fun t(version: ULong, delivery: Delivery) = timeline(message("m", 1, me = true, delivery = delivery)).copy(version = version)
        val failed = Delivery.Failed(ErrorInfo(ErrorKind.Network, null))
        room.publish(t(4u, failed))
        val answer = CompletableDeferred<Unit>()
        room.retryAnswer = answer
        s.retrySend("m")
        waitUntil("asked") { "retry:m" in room.calls }
        assertTrue(s.failures.retries.value.isEmpty())
        room.publish(t(5u, Delivery.Sending))
        answer.complete(Unit)
        val retry = s.failures.retries.await("told") { it.isNotEmpty() }
        assertEquals(mapOf("m" to FailedSaid.Retry(FailedSaid.At(1u, 4u), FailedSaid.At(1u, 5u))), retry)
    }

    @Test
    fun aNewEpochForgetsWhatWasReportedAndReportsOnlyTheNewList() = runBlocking<Unit> {
        val s = opened()
        s.screen(true)
        room.publish(timeline(message("a", 1), message("u", 2), divider = "u"))
        s.view.await("view") { it.messages == 2 }
        s.layout(listOf(OnScreen("u", false)), 1u, 1u)
        assertEquals(1, room.calls.count { it == "shown:u" })
        // A reset: the first view of the new timeline has no rows yet.
        room.publish(timeline(epoch = 2u, loading = true, divider = "u"))
        s.view.await("epoch 2") { it.epoch == 2uL }
        assertEquals(1, room.calls.count { it == "shown:u" })
        // The old list still on screen is no report about the new timeline.
        s.layout(listOf(OnScreen("u", false)), 1u, 1u)
        assertEquals(1, room.calls.count { it == "shown:u" })
        // The new list's rows are reported, also those that were on screen before.
        room.publish(timeline(message("a", 1), message("u", 2), epoch = 2u, divider = "u", viewing = 2u))
        s.view.await("rows") { it.messages == 2 && it.epoch == 2uL }
        s.layout(listOf(OnScreen("u", false)), 2u, 2u)
        assertEquals(2, room.calls.count { it == "shown:u" })
    }

    @Test
    fun aMessageTheUserOpenedStaysOpenUntilTheTimelineIsNew() = runBlocking<Unit> {
        val s = opened()
        val long = { epoch: ULong, revision: ULong ->
            timeline(message("m", 1, body = plain("a\n".repeat(1_000))).copy(revision = revision), message("n", 2, body = plain("b\n".repeat(1_000))), epoch = epoch)
        }
        fun model(v: TimelineView, id: String) = v.items.filterIsInstance<TimelineItem.Message>().single { it.row.id == id }.model
        room.publish(long(1u, 1u))
        val cut = s.view.await("cut") { it.messages == 2 }
        assertEquals(MorePlace.BODY, model(cut, "m").more)
        s.showMore("m")
        val open = s.view.await("opened") { model(it, "m").opened }
        assertEquals(1_000, model(open, "m").body!!.single().runs.single().text.count { it == '\n' })
        // The other row is as it was, and an edit or a reaction leaves the first open.
        assertEquals(MorePlace.BODY, model(open, "n").more)
        room.publish(long(1u, 2u))
        assertTrue(model(s.view.await("changed") { v -> v.items.any { it is TimelineItem.Message && it.row.revision == 2uL && it.row.id == "m" } }, "m").opened)
        room.publish(long(2u, 1u))
        assertFalse(model(s.view.await("a new timeline") { it.epoch == 2uL }, "m").opened)
    }

    @Test
    fun savedRowsReplacedByThePageAreReportedAgain() = runBlocking<Unit> {
        val s = opened()
        s.screen(true)
        // Saved rows while the first page loads: reported, and the facade ignores the report.
        room.publish(timeline(message("a", 1), message("u", 2), more = true, loading = true, saved = true))
        s.view.await("saved rows") { it.snapshot?.savedRows == true }
        s.layout(listOf(OnScreen("u", false)), 1u, 1u)
        assertEquals(1, room.calls.count { it == "shown:u" })
        // The page replaces them in the same timeline, as another viewing.
        room.publish(timeline(message("a", 1), message("u", 2), more = true, viewing = 2u))
        s.view.await("the page") { it.viewing == 2uL }
        s.layout(listOf(OnScreen("u", false)), 1u, 2u)
        assertEquals(2, room.calls.count { it == "shown:u" })
        // From then on, once per appearance as usual.
        s.layout(listOf(OnScreen("u", false)), 1u, 2u)
        assertEquals(2, room.calls.count { it == "shown:u" })
    }

    /**
     * A reconnect: the facade's account may be idle again, and its new timeline published, while
     * the list on screen is still the one from before, which lacks the messages missed. Whatever
     * that list reports carries its own viewing, never the newest snapshot's, so that the facade
     * can drop it; the new list's rows are reported under the new number.
     */
    @Test
    fun aLayoutOfTheOldTimelineIsReportedUnderItsOwnViewing() = runBlocking<Unit> {
        val s = opened()
        s.screen(true)
        room.publish(timeline(message("a", 1), message("live", 9)))
        s.view.await("view") { it.messages == 2 }
        val old = s.view.value
        s.layout(listOf(OnScreen("a", false)), old.epoch, old.viewing)
        // The messages missed come in between; the list has not drawn them.
        val missed = (2..8).map { message("m$it", it.toLong()) }.toTypedArray()
        room.publish(timeline(message("a", 1), *missed, message("live", 9), viewing = 5u))
        s.view.await("the new timeline") { it.viewing == 5uL }
        s.layout(listOf(OnScreen("a", false), OnScreen("live", false)), old.epoch, old.viewing)
        assertEquals(listOf<ULong>(1u, 1u), room.viewings.toList())
        // Drawn: a, still on screen, is reported again with the rest.
        s.layout(listOf(OnScreen("a", false), OnScreen("m2", false)), s.view.value.epoch, s.view.value.viewing)
        assertEquals(listOf("shown:a", "shown:live", "shown:a", "shown:m2"), room.calls.filter { it.startsWith("shown:") })
        assertEquals(listOf<ULong>(1u, 1u, 5u, 5u), room.viewings.toList())
    }

    @Test
    fun theFirstUnreadBelowTheRowsOnScreenIsTracked() = runBlocking<Unit> {
        val s = opened()
        s.screen(true)
        room.publish(timeline(message("a", 1), message("b", 2), message("u", 3), divider = "u", firstUnread = "u"))
        s.view.await("view") { it.messages == 3 }
        s.layout(listOf(OnScreen("a", false)), 1u, 1u)
        assertTrue(s.view.value.firstBelow)
        s.layout(listOf(OnScreen("b", false), OnScreen("u", false)), 1u, 1u)
        assertFalse(s.view.value.firstBelow)
        // After a mark and a new message the facade's first unread is the new row, while its
        // divider stays on the read one: "below" follows the first unread.
        s.layout(listOf(OnScreen("u", false)), 1u, 1u)
        room.publish(timeline(message("a", 1), message("b", 2), message("u", 3), message("n", 4), divider = "u", firstUnread = "n"))
        s.view.await("the new row below") { it.firstBelow }
        // Read (the facade names none): nothing below.
        room.publish(timeline(message("a", 1), message("b", 2), message("u", 3), message("n", 4), divider = "u"))
        s.view.await("nothing below") { it.epoch == 1uL && it.messages == 4 && !it.firstBelow }
    }

    @Test
    fun theFirstUnreadOnScreenAndALastingWaitAreTracked() = runBlocking<Unit> {
        val s = opened()
        s.screen(true)
        room.publish(timeline(message("a", 1), message("u", 2), divider = "u", firstUnread = "u", reading = RoomReading.FIRST_UNREAD))
        s.view.await("view") { it.messages == 2 }
        s.layout(listOf(OnScreen("a", false)), 1u, 1u)
        assertFalse(s.view.value.firstShown)
        s.layout(listOf(OnScreen("a", false), OnScreen("u", false)), 1u, 1u)
        assertTrue(s.view.value.firstShown)
        // A short wait shows as lasting only after a moment; any other state ends it.
        assertFalse(s.view.value.waitedLong)
        room.publish(timeline(message("a", 1), message("u", 2), reading = RoomReading.ASKING_SERVER))
        s.view.await("the wait lasted") { it.waitedLong }
        room.publish(timeline(message("a", 1), message("u", 2), reading = RoomReading.NOT_WAITING))
        s.view.await("no wait") { it.snapshot?.reading == RoomReading.NOT_WAITING && !it.waitedLong }
    }

    @Test
    fun aBarOnScreenStaysWhenItsRoomStartsCatchingUpAndANewOneWaits() = runBlocking<Unit> {
        val s = opened()
        s.screen(true)
        fun bar() = s.view.value.bar(null, s.visible.value)
        suspend fun show(reading: RoomReading, firstUnread: String? = null) {
            room.publish(timeline(message("u", 1), message("a", 2), divider = "u", firstUnread = firstUnread, reading = reading))
            s.view.await("view in $reading") { it.snapshot?.reading == reading }
        }
        // The first unread "u" is above the row on screen: the bar shows.
        show(RoomReading.FIRST_UNREAD, "u")
        s.layout(listOf(OnScreen("a", false)), 1u, 1u)
        assertNotNull(bar())
        // A connection drop and its catch-up: the bar on screen stays, in the first view drawn
        // in the new state too, also when the reason changes again.
        show(RoomReading.CATCHING_UP, "u")
        assertNotNull("the bar stays at the drop", bar())
        show(RoomReading.ASKING_SERVER, "u")
        assertNotNull(bar())
        show(RoomReading.OLDER_MESSAGES)
        assertNotNull(bar())
        show(RoomReading.CATCHING_UP)
        assertNotNull("the bar stays at the drop", bar())
        // A bar not on screen yet shows a short wait only after a moment: a catch-up after a
        // second, a question to the server after the facade's three seconds.
        for (r in listOf(RoomReading.CATCHING_UP, RoomReading.ASKING_SERVER)) {
            show(RoomReading.NOT_WAITING)
            assertNull(bar())
            val began = System.nanoTime()
            show(r)
            assertNull("not at once in $r", bar())
            s.view.await("the wait in $r lasted") { it.waitedLong }
            val waited = (System.nanoTime() - began) / 1_000_000
            assertTrue("$r waited $waited ms", waited >= UnreadBarRules.waitMs(r) - 50)
            assertNotNull(bar())
        }
        assertEquals(UnreadBarRules.SHORT_WAIT_MS, UnreadBarRules.waitMs(RoomReading.CATCHING_UP))
        assertTrue(UnreadBarRules.waitMs(RoomReading.ASKING_SERVER) > 3_000)
    }

    @Test
    fun aBarOnScreenNeverDropsOutForAFrameWhenItsRoomChangesState() = runBlocking<Unit> {
        // Every frame reads the bar from the latest value of each of its inputs. Sampled at every
        // emission of every input (unconfined: in the emitting thread, before anything else runs),
        // a bar on screen before and after a change of the room's state is never missing in
        // between: neither when a catch-up or a question to the server ends nor when one begins.
        fun snap(r: RoomReading) = when (r) {
            RoomReading.NOT_WAITING -> timeline(message("u", 1), message("a", 2), divider = "u", reading = r)
            RoomReading.OLDER_MESSAGES -> timeline(message("u", 1), message("a", 2), divider = "u", more = true, reading = r)
            else -> timeline(message("u", 1), message("a", 2), divider = "u", reading = r, firstUnread = "u")
        }
        val checked = mutableListOf<String>()
        for (p in RoomReading.entries) for (n in RoomReading.entries) {
            if (p == n || p == RoomReading.NOT_WAITING) continue
            val fake = FakeRoom()
            val s = session(open = { fake.observer = it; fake })
            s.phase.await("open") { it == RoomPhase.Open }
            s.screen(true)
            fun bar() = s.view.value.bar(null, s.visible.value) != null
            suspend fun show(r: RoomReading) {
                fake.publish(snap(r))
                s.view.await("view in $r") { it.snapshot?.reading == r }
            }
            show(RoomReading.NOT_WAITING)
            // The first unread "u" above the row on screen.
            s.layout(listOf(OnScreen("a", false)), 1u, 1u)
            // A short wait with its bar on screen begins under a bar.
            if (UnreadBarRules.shortWait(p)) show(RoomReading.FIRST_UNREAD)
            show(p)
            assertTrue("a bar in $p", bar())
            val seen = CopyOnWriteArrayList<Boolean>()
            val sampler = CoroutineScope(Dispatchers.Unconfined).launch {
                launch { s.view.collect { seen += bar() } }
                launch { s.visible.collect { seen += bar() } }
            }
            fake.publish(snap(n))
            s.view.await("view in $n") { it.snapshot?.reading == n }
            sampler.cancel()
            if (n == RoomReading.NOT_WAITING) {
                assertFalse("no bar once read", bar())
            } else {
                assertTrue("the bar stays from $p to $n", bar())
                assertFalse("no frame without the bar from $p to $n: $seen", false in seen)
                checked += "$p>$n"
            }
            s.close()
        }
        // Among them the four ends of a short wait under a bar.
        for (p in listOf(RoomReading.CATCHING_UP, RoomReading.ASKING_SERVER)) {
            for (n in listOf(RoomReading.FIRST_UNREAD, RoomReading.OLDER_MESSAGES)) assertTrue("$p>$n" in checked)
        }
    }

    @Test
    fun theComposerLinesAndRefusalsHaveTheirSentences() {
        assertNull(SendText.blocked(SendAvailability.Allowed))
        val lines = allSendAvailability.filter { it != SendAvailability.Allowed }.map { SendText.blocked(it)!! }
        assertEquals("each reason its own sentence", lines.size, lines.toSet().size)
        lines.forEach(::assertResolvable)
        assertEquals(text("e2e.composer_unavailable"), SendText.failure(ErrorInfo(ErrorKind.EncryptionRequired, null)))
        // The header's block when it says one.
        assertEquals(
            text("e2e.composer_waiting"),
            SendText.failure(ErrorInfo(ErrorKind.EncryptionRequired, null), SendAvailability.EncryptionRequired(EncryptionBlock.WAITING_KEYS)),
        )
        // An empty text never leaves the composer; with quotes, the quoted message is what was refused.
        assertEquals(text("mobile.error.internal"), SendText.failure(ErrorInfo(ErrorKind.InvalidArgument, "x")))
        assertEquals(
            text("mobile.composer.quote_unavailable"),
            SendText.failure(ErrorInfo(ErrorKind.InvalidArgument, "x"), quoting = true),
        )
        assertResolvable(SendText.failure(ErrorInfo(ErrorKind.MessageTooLong(5000u), null)))
        assertEquals(text("errors.send_network"), SendText.failure(ErrorInfo(ErrorKind.Network, null)))
    }

    @Test
    fun aBlankTextOrABlockedRoomSendsNothing() {
        val c = Composer()
        c.type("   \n ")
        assertFalse(c.state.value.canSend)
        assertNull(c.begin(SendAvailability.Allowed))
        c.type("hi")
        assertNull(c.begin(SendAvailability.ReadOnly))
        assertEquals("hi", c.state.value.text)
        assertEquals("hi", c.begin(SendAvailability.Allowed)?.text)
        c.type("x")
        assertNull("one send at a time", c.begin(SendAvailability.Allowed))
        c.refused(text("mobile.refusal.other"))
        assertEquals("hi\nx", c.state.value.text)
        c.type("hi")
        // A restored draft fills only an empty composer.
        c.restore("other")
        assertEquals("hi", c.state.value.text)
        val fresh = Composer()
        fresh.restore("saved")
        assertEquals("saved", fresh.state.value.text)
        assertEquals(1L, fresh.state.value.version)
        // Not while a send is under way (its text may come back).
        val busy = Composer()
        busy.type("a")
        busy.begin(SendAvailability.Allowed)
        busy.restore("saved")
        assertEquals("", busy.state.value.text)
    }

    @Test
    fun aFailedRowHasItsLinesAndASentOrPendingRowNone() {
        // The lines (and the buttons) belong to a row that failed or waits only.
        val failed = RowTexts.failed(Delivery.Failed(ErrorInfo(ErrorKind.Network, null)))
        assertEquals(listOf(text("room_timeline.not_sent"), text("errors.send_network")), failed)
        assertTrue(RowTexts.failed(Delivery.Sent).isEmpty())
        assertTrue(RowTexts.failed(Delivery.Sending).isEmpty())
        assertTrue(RetryRules.stillFailed(timeline(message("f", 1, delivery = Delivery.Failed(ErrorInfo(ErrorKind.Network, null)))), "f"))
        assertFalse(RetryRules.stillFailed(timeline(message("f", 1)), "f"))
        assertFalse(RetryRules.stillFailed(null, "f"))
    }

    /** A row that is sent by itself says what it waits for, not that it failed, and offers to send now. */
    @Test
    fun aWaitingRowSaysWhatItWaitsForAndOffersToSendNow() {
        val lines = mapOf(
            WaitReason.CONNECTION to listOf("mobile.room.waiting", "mobile.room.waiting_why"),
            WaitReason.EARLIER to listOf("cache.waiting_earlier"),
            WaitReason.NEXT_TRY to listOf("cache.waiting_retry"),
            WaitReason.ENCRYPTION to listOf("cache.waiting_key"),
            WaitReason.ROOM_KEY to listOf("cache.waiting_key_plain"),
        )
        assertEquals(WaitReason.entries.toSet(), lines.keys)
        for ((reason, keys) in lines) {
            val delivery = Delivery.Waiting(reason)
            // Also when an attempt may have arrived: it is looked for before it is sent again.
            for (maybe in listOf(false, true)) assertEquals(keys.map { text(it) }, RowTexts.failed(delivery, maybe = maybe))
            RowTexts.failed(delivery).forEach(::assertResolvable)
            // One of an encrypted room is not on the disk: nothing lets the person rely on it after the app's end.
            val until = if (reason == WaitReason.CONNECTION) "mobile.room.waiting_lost" else "mobile.composer.kept_until_closed"
            assertEquals(listOf(text(keys[0]), text(until)), RowTexts.failed(delivery, lost = true))
            RowTexts.failed(delivery, lost = true).forEach(::assertResolvable)
            val row = message("w", 1, delivery = delivery)
            assertTrue(RowPart.FAILED in CollapseRules.parts(row, shown = false, grouped = false, inRoom = true))
            assertTrue(RetryRules.stillFailed(timeline(row), "w"))
            // Nothing sends it into an encrypted room before the keys are there.
            val button = text("scheduled.send_now").takeIf { reason != WaitReason.ENCRYPTION }
            assertEquals(button, RowTexts.sendButton(delivery))
        }
        assertResolvable(text("scheduled.send_now"))
        assertEquals(text("room_timeline.retry"), RowTexts.sendButton(Delivery.Failed(ErrorInfo(ErrorKind.Network, null))))
        assertTrue(source("ui/MessageRow.kt").contains("if (again != null) TextButton("))
    }

    /** As after a restart: refused, and the server may have it. */
    @Test
    fun aFailedRowTheServerMayHaveSaysSo() {
        val delivery = Delivery.Failed(ErrorInfo(ErrorKind.Refused(Refusal.NOT_SENT), null))
        assertEquals(listOf(text("mobile.room.maybe_sent"), text("mobile.room.maybe_sent_why")), RowTexts.failed(delivery, maybe = true))
        // Without a reason of its own it is said once.
        assertEquals(listOf(text("room_timeline.not_sent")), RowTexts.failed(delivery))
        assertTrue(RowTexts.failed(Delivery.Sent, maybe = true).isEmpty())
        // Of one accepted encrypted, that it goes out only so comes first.
        assertEquals(
            listOf(text("mobile.room.maybe_sent"), text("mobile.e2e.only_encrypted")),
            RowTexts.failed(Delivery.Failed(ErrorInfo(ErrorKind.EncryptionRequired, null)), SendAvailability.Allowed, encrypts = false, maybe = true),
        )
        for (t in RowTexts.failed(delivery, maybe = true)) assertResolvable(t)
        assertTrue(source("ui/MessageRow.kt").contains("RowTexts.failed(row.delivery, send, encrypts, row.maybeSent, row.lostWithApp)"))
        // The second line only where there is one.
        assertTrue(source("ui/MessageRow.kt").contains("lines.getOrNull(1)?.let { Text(tr(it)"))
    }

    private fun source(path: String): String {
        val name = "src/main/kotlin/io/github/sokolcloud/rustket/$path"
        val file = listOf(java.io.File(name), java.io.File("app/$name")).firstOrNull { it.isFile } ?: error("$name not found")
        return SourceGuard.stripComments(file.readText())
    }

    @Test
    fun aKeyTypedOnATextTheSendTookNeverBringsItBack() {
        val c = Composer()
        c.type("burst1")
        val field = c.state.value.version
        assertEquals("burst1", c.begin(SendAvailability.Allowed)?.text)
        // The field, not drawn again yet, still holds the sent text: only the new letter counts.
        c.edit("burst1b", field)
        assertEquals("b", c.state.value.text)
        c.edit("burst1bc", field)
        assertEquals("bc", c.state.value.text)
        // A deletion in the old text is dropped; the field drawn again edits the new text.
        c.edit("burst", field)
        assertEquals("bc", c.state.value.text)
        val drawn = c.state.value.version
        c.edit("bcd", drawn, 3, 3)
        assertEquals("bcd", c.state.value.text)
        c.sent()
        assertEquals("bcd", c.state.value.text)
        assertFalse(c.state.value.sending)
        // The cursor is kept (a rotation rebuilds the field there).
        c.edit("bcd", c.state.value.version, 1, 2)
        assertEquals(1 to 2, c.state.value.selection())
        assertEquals(3 to 3, ComposerState("abc", selectionStart = 5, selectionEnd = 1).selection())
        // A draft is never in a log line through toString.
        assertFalse("bcd" in c.state.value.toString())
    }

    @Test
    fun aRefusalsReasonStaysUntilTheTextReallyChanges() {
        val c = restedComposer()
        c.type("too long")
        val typed = c.state.value.version
        assertEquals("too long", c.begin(SendAvailability.Allowed)?.text)
        val sending = c.state.value.version
        val reason = SendText.failure(ErrorInfo(ErrorKind.MessageTooLong(5000u), null))
        c.refused(reason)
        val back = c.state.value.version
        // The keyboard edits the rebuilt field by itself: its composing region, the cursor, the same text.
        c.edit("too long", back, 4, 8)
        c.edit("too long", back)
        // Late edits of the fields before (nothing typed): no change either.
        c.edit("", sending)
        c.edit("too long", typed)
        assertEquals(reason, c.state.value.error)
        assertEquals("too long", c.state.value.text)
        // The user changes the text: the reason goes.
        c.edit("too lon", back, 7, 7)
        assertNull(c.state.value.error)
        // A send again clears it as well.
        c.begin(SendAvailability.Allowed)
        c.refused(reason)
        assertEquals(reason, c.state.value.error)
        c.begin(SendAvailability.Allowed)
        assertNull(c.state.value.error)
    }

    @Test
    fun theCoreDraftComesInAndFollowsTheField() = runBlocking<Unit> {
        // Typed on another screen of this process: the core's draft fills the empty field.
        room.coreDraft = "kept in the core"
        val composer = Composer()
        val s = session(composer = composer)
        s.phase.await("open") { it == RoomPhase.Open }
        composer.state.await("the core's draft") { it.text == "kept in the core" }
        // The field's text goes to the core (the room list's mark), a send clears it.
        composer.type("typed here")
        waitUntil("the draft set") { room.coreDraft == "typed here" }
        s.send(composer, SendAvailability.Allowed)
        waitUntil("the draft cleared") { room.coreDraft == "" }
        // A field with text keeps it: the core's draft does not replace what was typed.
        room.coreDraft = "other"
        val typed = Composer().also { it.type("mine") }
        val t = session(composer = typed)
        t.phase.await("open") { it == RoomPhase.Open }
        waitUntil("mine set") { room.coreDraft == "mine" }
        assertEquals("mine", typed.state.value.text)
    }

    /**
     * After a process death the field may hold a saved state's text and the core its own draft: the
     * core's wins only when it holds the saved one, which the core was told of, whole.
     */
    @Test
    fun theNewerOfASavedTextAndTheCoresDraftStands() = runBlocking<Unit> {
        room.coreDraft = "refused before\nsaved"
        val told = Composer().also { it.restore("saved", told = true) }
        session(composer = told).phase.await("open") { it == RoomPhase.Open }
        told.state.await("the core's draft") { it.text == "refused before\nsaved" }
        assertEquals("refused before\nsaved", room.coreDraft)
        // Told to the core, but its write never reached the disk (full): the disk's draft is older.
        room.coreDraft = "old"
        val unwritten = Composer().also { it.restore("old and newer", told = true) }
        session(composer = unwritten).phase.await("open") { it == RoomPhase.Open }
        waitUntil("the newer text told") { room.coreDraft == "old and newer" }
        assertEquals("old and newer", unwritten.state.value.text)
        // Typed after the last flush, or before the room had opened.
        val untold = Composer().also { it.restore("saved later") }
        session(composer = untold).phase.await("open") { it == RoomPhase.Open }
        waitUntil("the saved text told") { room.coreDraft == "saved later" }
        assertEquals("saved later", untold.state.value.text)
        // The same text is left as it is: no new version, the cursor stays.
        val same = Composer().also { it.restore("saved later", told = true) }
        val version = same.state.value.version
        same.kept("saved later")
        assertEquals(version, same.state.value.version)
        // Where the core has none (an encrypted room after a restart), the saved one stays.
        same.kept("")
        assertEquals("saved later", same.state.value.text)
        // Changed since the restore, also while the core's was being read: typing wins.
        val typed = Composer().also { it.restore("saved", told = true) }
        typed.type("saved and more")
        typed.kept("the core's")
        assertEquals("saved and more", typed.state.value.text)
        // While a message is edited the core's draft waits aside.
        val editing = Composer().also { it.restore("saved", told = true) }
        editing.restoreEdit(SavedEdit("m", "edited", true, "source"))
        editing.kept("saved and the core's")
        assertEquals("edited", editing.state.value.text)
        assertEquals("saved and the core's", editing.state.value.draftText)
    }

    /** What the activity saves beside a draft: whether the core has that very text. */
    @Test
    fun aDraftIsToldOnlyOnceTheCoreHasIt() = runBlocking<Unit> {
        val composer = Composer()
        val s = session(composer = composer, draftPauseMs = 60_000)
        s.phase.await("open") { it == RoomPhase.Open }
        s.screen(true)
        waitUntil("the core's draft read") { composer.isTold }
        composer.type("typed")
        assertFalse(composer.isTold)
        s.screen(false)
        assertTrue(composer.isTold)
        composer.type("typed on")
        assertFalse(composer.isTold)
    }

    /** The process may end while a send is under way: the core still has the whole text, never its start alone. */
    @Test
    fun aSendLeavesTheDraftToTheCore() = runBlocking<Unit> {
        val gate = java.util.concurrent.CountDownLatch(1)
        room.sendAnswer = { gate.await(); "id" }
        val composer = Composer()
        val s = session(composer = composer, draftPauseMs = 60_000)
        try {
            s.phase.await("open") { it == RoomPhase.Open }
            s.screen(true)
            composer.type("the start")
            s.screen(false)
            s.screen(true)
            composer.type("the start and the end")
            s.send(composer, SendAvailability.Allowed)
            waitUntil("under way") { room.calls.any { it.startsWith("send:") } }
            assertEquals("the start and the end", room.coreDraft)
            // Home at once: the emptied field does not end the draft before the core took the text.
            s.screen(false)
            assertEquals("the start and the end", room.coreDraft)
        } finally {
            gate.countDown()
        }
        waitUntil("taken") { room.coreDraft == "" }
    }

    /** A send with a quote may wait long for older pages: its text is the core's draft meanwhile. */
    @Test
    fun aSendThatWaitsForAQuotesPageIsADraftUntilThen() = runBlocking<Unit> {
        val composer = Composer()
        val s = session(composer = composer, draftPauseMs = 60_000)
        s.phase.await("open") { it == RoomPhase.Open }
        val page = timeline(message("b", 2), more = true)
        room.publish(page)
        s.timeline.await("in") { it == page }
        val asked = CompletableDeferred<String>()
        room.older = {
            asked.complete(room.coreDraft)
            room.publish(timeline(message("a", 1), message("b", 2)))
        }
        composer.type("short")
        composer.addQuote(QuoteDraft("a", "bob", "quoted"))
        s.send(composer, SendAvailability.Allowed)
        assertEquals("short", withTimeout(10_000) { asked.await() })
        waitUntil("sent") { room.calls.any { it == "send:short|quoting:a" } }
    }

    /**
     * Each change of the core's draft recomputes the room list: the field's text goes to the core
     * once typing pauses, when the room is hidden or left, and an emptied field at once, never
     * at every keystroke.
     */
    @Test
    fun theCoreDraftFollowsTheFieldWhenTypingPauses() = runBlocking<Unit> {
        val composer = Composer()
        // A pause longer than the test: only hiding, leaving or emptying the field sends.
        val s = session(composer = composer, draftPauseMs = 60_000)
        s.phase.await("open") { it == RoomPhase.Open }
        s.screen(true)
        composer.type("h")
        composer.type("he")
        composer.type("hel")
        Thread.sleep(300)
        assertTrue("sent while typing: ${room.drafts}", room.drafts.isEmpty())
        // Hidden (another screen over the room, the app in the background): sent now.
        s.screen(false)
        waitUntil("the draft on hiding") { room.drafts.toList() == listOf("hel") }
        s.screen(true)
        composer.type("hello")
        // An emptied field (a send, cleared by hand) at once.
        composer.type("")
        waitUntil("the draft cleared") { room.drafts.lastOrNull() == "" }
        assertEquals(listOf("hel", ""), room.drafts.toList())
        // Left: what was typed goes before the handle is released.
        composer.type("bye")
        s.close()
        assertEquals(listOf("hel", "", "bye"), room.drafts.toList())
        assertEquals("detach", room.calls.last())
    }

    @Test
    fun theDrawnDividerStaysWhenTheFacadeDropsIt() = runBlocking<Unit> {
        val s = opened()
        room.publish(timeline(message("a", 1), message("u", 2), divider = "u"))
        s.view.await("view") { it.messages == 2 }
        // A jump to the bottom shows the room again; read, the facade names no divider.
        room.publish(timeline(message("a", 1), message("u", 2), message("b", 3)))
        val kept = s.view.await("kept") { it.messages == 3 }
        assertTrue(kept.items.any { it == TimelineItem.Divider("u") })
        // A new timeline starts without it.
        room.publish(timeline(message("a", 1), message("u", 2), epoch = 2u))
        val fresh = s.view.await("epoch 2") { it.epoch == 2uL }
        assertFalse(fresh.items.any { it is TimelineItem.Divider })
    }

    @Test
    fun theListMemoryIsTheSessionsForOneTimeline() {
        val s = session(ready = { false })
        val one = s.listMemory(1u)
        assertTrue(one === s.listMemory(1u))
        val two = s.listMemory(2u)
        assertFalse(one === two)
        assertEquals(2uL, two.epoch)
    }

    @Test
    fun aSavedDraftComesBackOnlyToItsUser() {
        val owners = DraftOwners()
        assertFalse("nobody named", owners.restores("S", null))
        assertNull(owners.of("S"))
        assertTrue(owners.restores("S", "alice"))
        assertEquals("alice", owners.of("S"))
        // bob signs in after that: alice's restored drafts go as her typed ones.
        assertTrue(owners.signedIn("S", "bob"))
        assertFalse(owners.restores("S", "alice"))
        assertTrue(owners.restores("T", "alice"))
    }

    @Test
    fun aClearedComposerHoldsNothingOfItsUser() {
        val c = Composer()
        c.type("draft")
        c.addQuote(QuoteDraft("q", "bob", "quoted"))
        c.restoreEdit(SavedEdit("m", "edited", true, "source"))
        c.told("draft")
        val field = c.state.value.version
        c.clear()
        val s = c.state.value
        assertEquals("" to "", s.text to s.draftText)
        assertTrue(s.draftQuotes.isEmpty() && s.editing == null && !c.isTold)
        // A key on the field as it was drawn before brings nothing back.
        c.edit("edited x", field)
        assertEquals("", c.state.value.draftText)
    }

    @Test
    fun aDraftKeepsToItsUserAndFitsTheSavedState() {
        val owners = DraftOwners()
        assertFalse(owners.signedIn("S", "alice"))
        // The server ended the session; alice signs in again: her drafts stay.
        assertFalse(owners.signedIn("S", "alice"))
        // bob signs in there: alice's drafts go.
        assertTrue(owners.signedIn("S", "bob"))
        owners.forget("S")
        assertFalse(owners.signedIn("S", "carol"))
        assertNull(DraftRules.forSavedState(null))
        assertNull(DraftRules.forSavedState(""))
        assertEquals("short", DraftRules.forSavedState("short"))
        val long = "x".repeat(DraftRules.MAX_SAVED + 10)
        assertEquals(DraftRules.MAX_SAVED, DraftRules.forSavedState(long)!!.length)
        // A pair of surrogates is never cut in two.
        val emoji = "x".repeat(DraftRules.MAX_SAVED - 1) + "😀"
        assertEquals(DraftRules.MAX_SAVED - 1, DraftRules.forSavedState(emoji)!!.length)
    }

    @Test
    fun aChangedEditWaitsInTheRoomWhenItIsLeftWithoutTheQuestion() = runBlocking<Unit> {
        val composer = Composer()
        composer.type("draft")
        val s = session(composer = composer)
        s.phase.await("open") { it == RoomPhase.Open }
        s.actions.beginEdit("m")
        composer.state.await("editing") { it.editing != null }
        composer.type("changed")
        // A link or a notification switches the room: nobody was asked, nothing is lost.
        s.close()
        assertEquals("changed", composer.state.value.text)
        assertNotNull(composer.state.value.editing)
        assertEquals("draft", composer.state.value.draftText)
        // An unchanged edit goes with the room, the draft comes back.
        val t = session(composer = composer)
        t.phase.await("open") { it == RoomPhase.Open }
        composer.cancelEdit()
        t.actions.beginEdit("m")
        composer.state.await("editing") { it.editing != null }
        t.close()
        assertNull(composer.state.value.editing)
        assertEquals("draft", composer.state.value.text)
    }
}
