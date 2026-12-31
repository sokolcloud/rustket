package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.cancelAndAwait
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.RoomObserver
import io.github.sokolcloud.rustket.ffi.UploadRow
import io.github.sokolcloud.rustket.ffi.UploadState
import io.github.sokolcloud.rustket.waitUntil
import java.io.File
import java.io.IOException
import java.io.InputStream
import java.nio.file.Files
import java.time.ZoneId
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.job
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withContext
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** The "Send files" sheet: staging, removing, sending in order, refusals, the end of the sheet; the copies' end through a room. */
class SendSheetTest {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val root: File = Files.createTempDirectory("sheet").toFile()
    private val deleted = CopyOnWriteArrayList<String>()
    private val taken = CopyOnWriteArrayList<String>()
    private val sent = CopyOnWriteArrayList<String>()

    /** Items whose staging began. */
    private val entered = CopyOnWriteArrayList<String>()

    /** Each item's staging waits for its gate (by the item's name) when one is set. */
    private val stageGates = ConcurrentHashMap<String, CompletableDeferred<Unit>>()

    /** Each `send_file` waits for its answer (by the file's name) when one is set. */
    private val sendGates = ConcurrentHashMap<String, CompletableDeferred<Result<String>>>()

    @After
    fun stop() {
        scope.cancelAndAwait()
        root.deleteRecursively()
    }

    private class Item(val name: String, val size: Long = 3, val failing: Boolean = false) : PickedItem {
        override fun describe() = PickedMeta(name, "application/pdf", size)

        override fun open(): InputStream = if (failing) throw IOException("gone") else ByteArray(size.toInt()).inputStream()
    }

    /** [stubborn]: a staging that ignores its stop (a copy that lands after its item was removed). */
    private fun sheet(stubborn: Boolean = false): SendSheet = SendSheet(
        scope = CoroutineScope(scope.coroutineContext + SupervisorJob(scope.coroutineContext.job)),
        sendScope = scope,
        stage = { item, max, active ->
            if (stubborn) {
                withContext(NonCancellable) {
                    entered += item.describe().displayName.orEmpty()
                    stageGates[item.describe().displayName]?.await()
                    Staging.stage(root, item, max, { null }) { true }
                }
            } else {
                stageGates[item.describe().displayName]?.await()
                Staging.stage(root, item, max, { null }, active)
            }
        },
        send = { copy, text, readable ->
            sent += "${copy.name}|$text" + if (readable) "|readable" else ""
            sendGates[copy.name]?.await()?.getOrThrow() ?: "id-${copy.name}"
        },
        taken = { id, copy -> taken += "$id:${copy.name}" },
        problemOf = { e -> UploadText.of(ErrorText.info(e), null, 100) },
        delete = { dir ->
            deleted += dir.listFiles().orEmpty().joinToString { it.name }
            dir.deleteRecursively()
        },
        log = {},
        cancels = { cancels },
        withdraw = { id -> withdrawn += id },
    )

    /** How often everything being sent was cancelled. */
    @Volatile private var cancels = 0
    private val withdrawn = CopyOnWriteArrayList<String>()

    /** "Cancel" of the notification: the file being checked is withdrawn once accepted, the others stay in the sheet. */
    @Test
    fun aCancelOfEverythingEndsTheHandingOver() {
        val s = sheet()
        s.add(listOf(Item("a.pdf"), Item("b.pdf"), Item("c.pdf")), null)
        ready(s, 3)
        sendGates["b.pdf"] = CompletableDeferred()
        s.send()
        waitUntil("b being checked") { sent.size == 2 }
        cancels++
        sendGates["b.pdf"]!!.complete(Result.success("u-b"))
        runBlocking { s.state.await("ended") { !it.sending } }
        assertEquals(listOf("a.pdf|null", "b.pdf|null"), sent.toList())
        assertEquals(listOf("u-b"), withdrawn.toList())
        assertEquals(listOf("c.pdf"), names(s))
        // Send again sends it: the cancel was of what went before.
        s.send()
        runBlocking { s.state.await("all went") { !it.open } }
        assertEquals("c.pdf|null", sent.last())
        assertEquals(listOf("u-b"), withdrawn.toList())
    }

    /** Only the send that was agreed to says so to the facade, for each of its files; the next one does not. */
    @Test
    fun onlyAnAgreedSendGoesReadable() {
        val s = sheet()
        s.add(listOf(Item("a.pdf"), Item("b.pdf")), null)
        ready(s, 2)
        s.send(readable = true)
        runBlocking { s.state.await("all went") { !it.open } }
        s.add(listOf(Item("c.pdf")), null)
        ready(s, 1)
        s.send()
        runBlocking { s.state.await("went") { !it.open } }
        assertEquals(listOf("a.pdf|null|readable", "b.pdf|null|readable", "c.pdf|null"), sent.toList())
    }

    private fun names(s: SendSheet) = s.state.value.items.map { it.name }

    private fun ready(s: SendSheet, n: Int) = runBlocking {
        s.state.await("$n staged") { st -> st.items.size == n && st.items.none { it.copying } }
    }

    @Test
    fun pickedItemsAreStagedInOrderAtMostTenAtATime() {
        val s = sheet()
        stageGates["b.pdf"] = CompletableDeferred()
        val left = s.add(listOf(Item("a.pdf"), Item("b.pdf")), 100)
        assertEquals(0, left)
        runBlocking { s.state.await("a staged") { st -> st.items.first().copy != null } }
        // The second still copies: shown, no name yet, Send waits.
        val second = s.state.value.items[1]
        assertTrue(second.copying)
        assertEquals("", second.name)
        assertFalse(s.state.value.canSend)
        stageGates["b.pdf"]!!.complete(Unit)
        ready(s, 2)
        assertEquals(listOf("a.pdf", "b.pdf"), names(s))
        assertEquals(3L, s.state.value.items[0].size)
        assertTrue(s.state.value.canSend)
        assertTrue(s.state.value.open)
        // Twelve picked: ten taken, two told.
        val many = sheet()
        assertEquals(2, many.add((1..12).map { Item("f$it.pdf") }, null))
        ready(many, 10)
    }

    @Test
    fun aFileOverTheLimitOrUnreadableStaysWithItsSentenceAndCannotBeSent() {
        val s = sheet()
        s.add(listOf(Item("big.pdf", size = 101), Item("bad.pdf", failing = true)), 100)
        ready(s, 2)
        val (big, bad) = s.state.value.items
        assertEquals(FileProblem.TooLarge(100), big.problem)
        assertNull(big.copy)
        assertEquals(UploadText.unreadable(), bad.problem)
        assertNull(bad.copy)
        assertFalse(s.state.value.canSend)
        // Nothing of them was kept.
        assertEquals(emptyList<File>(), root.listFiles().orEmpty().toList())
        // The camera's picture over the limit: refused, and its file goes.
        val dir = Staging.newDir(root)
        val photo = File(dir, "IMG.jpg").apply { writeBytes(ByteArray(200)) }
        s.addCopy(StagedCopy(photo, "IMG.jpg", "image/jpeg", 200), 100)
        assertEquals(FileProblem.TooLarge(100), s.state.value.items.last().problem)
        assertEquals(listOf("IMG.jpg"), deleted.toList())
    }

    /** An item whose provider fails across the binder with a runtime exception, in [describe] or in [open]. */
    private class Throwing(val name: String, val inDescribe: Boolean) : PickedItem {
        override fun describe(): PickedMeta = if (inDescribe) throw IllegalArgumentException("Unknown URI") else PickedMeta(name, "application/pdf", 3)

        override fun open(): InputStream = throw IllegalStateException("provider died")
    }

    @Test
    fun aProviderThatThrowsARuntimeExceptionFailsOnlyItsItem() {
        val s = sheet()
        s.add(listOf(Item("a.pdf"), Throwing("x.pdf", inDescribe = true), Throwing("y.pdf", inDescribe = false), Item("b.pdf")), 100)
        ready(s, 4)
        val items = s.state.value.items
        assertEquals(listOf(null, UploadText.unreadable(), UploadText.unreadable(), null), items.map { it.problem })
        // The others go on, and Send with them.
        assertTrue(s.state.value.canSend)
        s.send()
        runBlocking { s.state.await("sent") { st -> !st.sending && st.items.size == 2 } }
        assertEquals(listOf("a.pdf|null", "b.pdf|null"), sent.toList())
        // On the disk: the two copies taken for their uploads, nothing of the failed ones.
        assertEquals(listOf("a.pdf", "b.pdf"), root.listFiles().orEmpty().flatMap { d -> d.list().orEmpty().toList() }.sorted())
    }

    @Test
    fun anItemRefusedBeforeOrDuringItsCopyIsNamedNeverPreparing() {
        val s = sheet()
        stageGates["slow.pdf"] = CompletableDeferred()
        s.add(listOf(Item("big.pdf", size = 101), Item("bad.pdf", failing = true), Throwing("?", inDescribe = true), Item("slow.pdf")), 100)
        runBlocking { s.state.await("three settled") { st -> st.items.count { !it.copying } == 3 } }
        val (big, bad, nameless, slow) = s.state.value.items
        assertEquals("big.pdf", big.name)
        assertEquals(SheetLabel.NAME, big.label)
        assertEquals("bad.pdf", bad.name)
        assertEquals(SheetLabel.NAME, bad.label)
        // No name known: a neutral one, not "Preparing…".
        assertEquals(SheetLabel.FILE, nameless.label)
        // Only an item still copied without a name says "Preparing…".
        assertEquals(SheetLabel.PREPARING, slow.label)
        stageGates["slow.pdf"]!!.complete(Unit)
        ready(s, 4)
        assertEquals(SheetLabel.NAME, s.state.value.items[3].label)
        // Over the limit while copying (the provider claimed no size): named too.
        val t = sheet()
        t.add(listOf(Item("liar.pdf", size = 101).let { i -> object : PickedItem by i { override fun describe() = PickedMeta("liar.pdf", null, null) } }), 100)
        ready(t, 1)
        val liar = t.state.value.items.single()
        assertEquals(FileProblem.TooLarge(100), liar.problem)
        assertEquals("liar.pdf", liar.name)
    }

    @Test
    fun removeDeletesTheCopyAndAnItemRemovedWhileCopyingLeavesNothing() {
        val s = sheet()
        stageGates["slow.pdf"] = CompletableDeferred()
        s.add(listOf(Item("a.pdf"), Item("slow.pdf")), null)
        runBlocking { s.state.await("a staged") { st -> st.items.first().copy != null } }
        s.remove(s.state.value.items[0].key)
        assertEquals(listOf("a.pdf"), deleted.toList())
        // Removed while it waits to be copied: the copy, once made, is not kept.
        s.remove(s.state.value.items[0].key)
        stageGates["slow.pdf"]!!.complete(Unit)
        assertFalse(s.state.value.open)
        waitUntil("nothing staged") { root.listFiles().orEmpty().isEmpty() }
        // A copy that lands after its item was removed is deleted then.
        val t = sheet(stubborn = true)
        stageGates["late.pdf"] = CompletableDeferred()
        t.add(listOf(Item("late.pdf")), null)
        waitUntil("late copy under way") { "late.pdf" in entered }
        t.remove(t.state.value.items.single().key)
        stageGates["late.pdf"]!!.complete(Unit)
        waitUntil("late copy deleted") { "late.pdf" in deleted }
        waitUntil("nothing staged") { root.listFiles().orEmpty().isEmpty() }
    }

    @Test
    fun sendGoesInOrderWithTheTextOnTheFirstFileAndTheSheetClosesWhenAllWent() {
        val s = sheet()
        s.add(listOf(Item("a.pdf"), Item("b.pdf"), Item("c.pdf")), null)
        ready(s, 3)
        s.setText("look at these")
        sendGates["a.pdf"] = CompletableDeferred()
        s.send()
        waitUntil("a sent") { sent.size == 1 }
        // One at a time: the first is under way, nothing else.
        assertTrue(s.state.value.sending)
        assertTrue(s.state.value.items[0].sending)
        assertEquals(listOf("a.pdf|look at these"), sent.toList())
        // The field is read-only meanwhile, and the sheet stays.
        s.setText("changed")
        s.dismiss()
        assertEquals("look at these", s.state.value.text)
        sendGates["a.pdf"]!!.complete(Result.success("u-a"))
        runBlocking { s.state.await("all went") { !it.open } }
        assertEquals(listOf("a.pdf|look at these", "b.pdf|null", "c.pdf|null"), sent.toList())
        assertEquals(listOf("u-a:a.pdf", "id-b.pdf:b.pdf", "id-c.pdf:c.pdf"), taken.toList())
        assertEquals("", s.state.value.text)
        assertFalse(s.state.value.sending)
        // Taken copies stay for their uploads.
        assertEquals(emptyList<String>(), deleted.toList())
        assertEquals(3, root.listFiles()!!.size)
    }

    /** A field that leaves with the sheet writes its text once more (the keyboard ends its underlined word). */
    @Test
    fun aClosedSheetTakesNoText() {
        val s = sheet()
        s.add(listOf(Item("a.pdf")), null)
        ready(s, 1)
        s.setText("two pictures")
        s.send()
        runBlocking { s.state.await("sent") { !it.open && !it.sending } }
        s.setText("two pictures")
        assertEquals("", s.state.value.text)
        s.add(listOf(Item("b.pdf")), null)
        ready(s, 1)
        s.setText("never mind")
        s.dismiss()
        s.setText("never mind")
        assertEquals("", s.state.value.text)
        s.add(listOf(Item("c.pdf")), null)
        ready(s, 1)
        assertEquals("", s.state.value.text)
        s.setText("this one")
        assertEquals("this one", s.state.value.text)
    }

    @Test
    fun aRefusedFileStaysWithItsSentenceTheOthersGoAndTheTextGoesWithTheFirstTaken() {
        val s = sheet()
        s.add(listOf(Item("a.pdf"), Item("b.pdf"), Item("c.pdf")), null)
        ready(s, 3)
        s.setText("hi")
        sendGates["a.pdf"] = CompletableDeferred(Result.failure(FfiException.Refused(Refusal.FILE_EMPTY)))
        s.send()
        runBlocking { s.state.await("sent") { !it.sending && it.items.size == 1 } }
        assertEquals(listOf("a.pdf|hi", "b.pdf|hi", "c.pdf|null"), sent.toList())
        val left = s.state.value.items.single()
        assertEquals("a.pdf", left.name)
        assertEquals(FileProblem.Said(text("room_composer.upload.empty")), left.problem)
        assertFalse(left.sending)
        assertEquals("", s.state.value.text)
        // Sent again (the cause may be gone): it goes this time, and the sheet closes.
        sendGates.remove("a.pdf")
        s.send()
        runBlocking { s.state.await("closed") { !it.open } }
        assertEquals("id-a.pdf:a.pdf", taken.last())
    }

    @Test
    fun aRefusalOfTheTextStopsTheSendAndKeepsEverything() {
        val s = sheet()
        s.add(listOf(Item("a.pdf"), Item("b.pdf")), null)
        ready(s, 2)
        s.setText("/leave")
        sendGates["a.pdf"] = CompletableDeferred(Result.failure(FfiException.Refused(Refusal.COMMAND_NOT_SENT)))
        s.send()
        runBlocking { s.state.await("refused") { !it.sending && it.textProblem != null } }
        assertEquals(listOf("a.pdf|/leave"), sent.toList())
        assertEquals(FileProblem.Said(text("mobile.refusal.command_not_sent")), s.state.value.textProblem)
        assertEquals("/leave", s.state.value.text)
        assertEquals(listOf("a.pdf", "b.pdf"), names(s))
        assertTrue(s.state.value.items.all { it.problem == null && !it.sending })
        // Typing clears the sentence.
        s.setText("hello")
        assertNull(s.state.value.textProblem)
    }

    @Test
    fun theSheetEndsWithItsScreenAndASendUnderWayStillSettlesItsFile() {
        val s = sheet()
        s.add(listOf(Item("a.pdf"), Item("b.pdf")), null)
        ready(s, 2)
        sendGates["a.pdf"] = CompletableDeferred()
        s.send()
        waitUntil("a under way") { sent.size == 1 }
        s.close()
        // b goes at once; a waits for its answer.
        assertEquals(listOf("b.pdf"), deleted.toList())
        sendGates["a.pdf"]!!.complete(Result.success("u-a"))
        runBlocking { s.state.await("ended") { !it.sending && !it.open } }
        assertEquals(listOf("u-a:a.pdf"), taken.toList())
        assertEquals(listOf("a.pdf|null"), sent.toList())
        assertEquals(1, root.listFiles()!!.size)
        // A copy still being made when the sheet ends is never kept.
        val u = sheet()
        stageGates["slow.pdf"] = CompletableDeferred()
        u.add(listOf(Item("slow.pdf")), null)
        u.close()
        stageGates["slow.pdf"]!!.complete(Unit)
        assertFalse(u.state.value.open)
        waitUntil("only a's copy") { root.listFiles()!!.size == 1 }
        // A picked item after the end is not taken.
        assertEquals(1, s.add(listOf(Item("late.pdf")), null))
        // A refused one under way at the end is deleted once it answered.
        val t = sheet()
        t.add(listOf(Item("x.pdf")), null)
        ready(t, 1)
        sendGates["x.pdf"] = CompletableDeferred()
        t.send()
        waitUntil("x under way") { sent.size == 2 }
        t.close()
        sendGates["x.pdf"]!!.complete(Result.failure(FfiException.Refused(Refusal.UPLOADS_OFF)))
        waitUntil("x deleted") { "x.pdf" in deleted }
    }

    @Test
    fun dismissDeletesEveryCopy() {
        val s = sheet()
        s.add(listOf(Item("a.pdf"), Item("b.pdf")), null)
        ready(s, 2)
        s.dismiss()
        assertFalse(s.state.value.open)
        assertEquals(setOf("a.pdf", "b.pdf"), deleted.toSet())
    }

    /** A drag or a tap outside loses no message; "Cancel" and Back close the sheet over it. */
    @Test
    fun aGestureClosesOnlyASheetWithoutAMessage() {
        assertTrue(SheetState().closesByGesture)
        assertTrue("blank", SheetState(text = " \n\u3000").closesByGesture)
        assertFalse(SheetState(text = "a").closesByGesture)
        assertFalse(SheetState(sending = true).closesByGesture)
        val s = sheet()
        s.add(listOf(Item("a.pdf")), 100)
        ready(s, 1)
        s.setText("for you")
        assertFalse(s.state.value.closesByGesture)
        s.dismiss()
        assertFalse(s.state.value.open)
        val ui = File("src/main/kotlin/io/github/sokolcloud/rustket/ui/SendFiles.kt").readText()
        assertTrue(ui.contains("confirmValueChange = { it != SheetValue.Hidden || sheet.state.value.closesByGesture },"))
        assertTrue(ui.contains("val gesture = { if (sheet.state.value.closesByGesture) sheet.dismiss() }"))
        assertTrue(ui.contains("AppSheet(onDismissRequest = gesture,"))
        assertTrue(ui.contains("TextButton(onClick = sheet::dismiss, enabled = !state.sending)"))
    }

    /** Through a room's session: a file accepted after a cancel of everything is cancelled by its id. */
    @Test
    fun aRoomWithdrawsWhatACancelSpared() = runBlocking<Unit> {
        val room = FakeRoom()
        val all = java.util.concurrent.atomic.AtomicInteger()
        val s = RoomSession(
            OpenRoom("S", "R"),
            CoroutineScope(scope.coroutineContext + SupervisorJob(scope.coroutineContext.job)),
            scope,
            { obs: RoomObserver ->
                room.observer = obs
                room
            },
            { ZoneId.of("UTC") },
            {},
            {},
            stage = { item, max, active -> Staging.stage(root, item, max, { null }, active) },
            uploadCancels = all::get,
        )
        s.start { true }
        s.phase.await("open") { it == RoomPhase.Open }
        s.sheet.add(listOf(Item("a.pdf")), null)
        s.sheet.state.await("staged") { st -> st.items.singleOrNull()?.copy != null }
        val checked = CompletableDeferred<Unit>()
        room.fileAnswer = { name, _ ->
            checked.await()
            "up-$name"
        }
        s.sheet.send()
        waitUntil("being checked") { room.calls.any { it.startsWith("file:") } }
        all.incrementAndGet()
        checked.complete(Unit)
        waitUntil("withdrawn") { "cancel upload:up-a.pdf" in room.calls }
        s.close()
    }

    /** The room is closed, or closing, when the file is accepted: the account's uploads are cancelled once more. */
    @Test
    fun aClosedRoomLeavesTheWithdrawalToTheAccount() = runBlocking<Unit> {
        for (closing in listOf(false, true)) {
            val room = FakeRoom()
            val all = java.util.concurrent.atomic.AtomicInteger()
            val again = java.util.concurrent.atomic.AtomicInteger()
            val s = RoomSession(
                OpenRoom("S", "R"),
                CoroutineScope(scope.coroutineContext + SupervisorJob(scope.coroutineContext.job)),
                scope,
                { obs: RoomObserver ->
                    room.observer = obs
                    room
                },
                { ZoneId.of("UTC") },
                {},
                {},
                stage = { item, max, active -> Staging.stage(root, item, max, { null }, active) },
                uploadCancels = all::get,
                cancelUploads = { again.incrementAndGet() },
            )
            s.start { true }
            s.phase.await("open") { it == RoomPhase.Open }
            s.sheet.add(listOf(Item("a.pdf")), null)
            s.sheet.state.await("staged") { st -> st.items.singleOrNull()?.copy != null }
            val checked = CompletableDeferred<Unit>()
            room.fileAnswer = { name, _ ->
                checked.await()
                "up-$name"
            }
            // The handle went between the look and the call.
            room.uploadAnswer = { throw FfiException.UnknownRoom() }
            s.sheet.send()
            waitUntil("being checked") { room.calls.any { it.startsWith("file:") } }
            all.incrementAndGet()
            if (!closing) s.close()
            checked.complete(Unit)
            waitUntil("the account's") { again.get() == 1 }
            assertEquals(closing, "cancel upload:up-a.pdf" in room.calls)
            s.close()
        }
    }

    /** Through a room's session: a file sent from its sheet keeps its copy until its row has left the handle's list. */
    @Test
    fun aCopyTakenByTheRoomGoesWhenItsRowLeavesTheList() = runBlocking<Unit> {
        val room = FakeRoom()
        val gone = CopyOnWriteArrayList<File>()
        val staged = StagedFiles { gone += it }
        val posted = CopyOnWriteArrayList<LocalizedText>()
        val s = RoomSession(
            OpenRoom("S", "R"),
            CoroutineScope(scope.coroutineContext + SupervisorJob(scope.coroutineContext.job)),
            scope,
            { obs: RoomObserver ->
                room.observer = obs
                room
            },
            { ZoneId.of("UTC") },
            { posted += it },
            {},
            staged = staged,
            stage = { item, max, active -> Staging.stage(root, item, max, { null }, active) },
            deleteCopy = { gone += it },
        )
        s.start { true }
        s.phase.await("open") { it == RoomPhase.Open }
        room.publishUploads(emptyList())
        s.uploads.await("first list") { it != null }
        s.sheet.add(listOf(Item("a.pdf")), null)
        s.sheet.state.await("staged") { st -> st.items.singleOrNull()?.copy != null }
        val dir = s.sheet.state.value.items.single().copy!!.dir
        // Of a picture its sides go with it.
        s.sheet.state.value.items.single().copy!!.sides = 3 to 4
        s.sheet.send(readable = true)
        s.sheet.state.await("sent") { !it.open }
        assertEquals(listOf("file:a.pdf|null|3x4|readable"), room.calls.filter { it.startsWith("file:") })
        assertTrue(staged.holds("up-a.pdf"))
        // A list from before the send that arrives late: the copy stays (the facade's list holds it).
        val judged = s.uploadsJudged.value
        room.observer!!.onUploads(listOf(UploadRow("old", "old.pdf", 1u, 0u, UploadState.Waiting)))
        s.uploadsJudged.await("late list judged") { it > judged }
        assertTrue(staged.holds("up-a.pdf"))
        // Waiting, then uploading: kept.
        room.publishUploads(listOf(UploadRow("up-a.pdf", "a.pdf", 3u, 0u, UploadState.Waiting)))
        s.uploads.await("listed") { it?.size == 1 }
        room.publishUploads(listOf(UploadRow("up-a.pdf", "a.pdf", 3u, 1u, UploadState.Uploading)))
        s.uploads.await("uploading") { it?.singleOrNull()?.state == UploadState.Uploading }
        // The list's collector judged these lists: a marker list after them, also held.
        room.publishUploads(listOf(UploadRow("up-a.pdf", "a.pdf", 3u, 2u, UploadState.Uploading)))
        s.uploads.await("marker") { it?.singleOrNull()?.sent == 2uL }
        assertEquals(emptyList<File>(), gone.toList())
        assertTrue(staged.holds("up-a.pdf"))
        // Posted: it left the list, and its copy goes.
        room.publishUploads(emptyList())
        waitUntil("copy deleted") { gone.toList() == listOf(dir) }
        assertFalse(staged.holds("up-a.pdf"))
        // The strip's buttons go to the handle; nothing changes before its list does.
        s.cancelUpload("u2")
        waitUntil("cancel asked") { "cancel upload:u2" in room.calls }
        s.retryUpload("u3")
        waitUntil("retry asked") { "retry upload:u3" in room.calls }
        s.discardUpload("u4")
        assertTrue("discard upload:u4" in room.calls)
        // A refused retry is said; an id no longer listed is not.
        room.uploadAnswer = { id ->
            throw when (id) {
                "u5" -> FfiException.Refused(Refusal.UPLOADS_OFF)
                "u7" -> FfiException.EncryptionRequired()
                else -> FfiException.InvalidArgument("gone")
            }
        }
        s.retryUpload("u5")
        s.retryUpload("u6")
        s.retryUpload("u7")
        waitUntil("all answered") {
            s.uploadBusy.value.isEmpty() && listOf("u5", "u6", "u7").all { "retry upload:$it" in room.calls } && posted.size >= 2
        }
        // A file that could no longer be encrypted says so, not the composer's sentence.
        assertEquals(setOf(text("room_composer.upload.disabled"), text("mobile.e2e.file_not_encrypted")), posted.toSet())
        assertEquals(2, posted.size)
        s.close()
    }
}
