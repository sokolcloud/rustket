package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.cancelAndAwait
import io.github.sokolcloud.rustket.ffi.CutUpload
import io.github.sokolcloud.rustket.ffi.EncryptionBlock
import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.RoomEncryption
import io.github.sokolcloud.rustket.ffi.RoomKeyState
import io.github.sokolcloud.rustket.ffi.SendAvailability
import io.github.sokolcloud.rustket.ffi.SendEncryption
import io.github.sokolcloud.rustket.ffi.TextValue
import io.github.sokolcloud.rustket.ffi.UnencryptedReason
import io.github.sokolcloud.rustket.ffi.UploadAvailability
import io.github.sokolcloud.rustket.ffi.UploadRow
import io.github.sokolcloud.rustket.ffi.UploadState
import io.github.sokolcloud.rustket.l10n.L10nTable
import java.io.IOException
import java.io.InputStream
import java.nio.file.Files
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Test

/**
 * Pictures and files, looked at and sent, against `mobile/rules/files.json`, the table they share
 * with the iPhone app (docs/mobile.md, "Rule tables").
 */
class FilesTableTest {
    private val table by lazy {
        RuleTable("files.json", "place", "tap", "picture", "types", "names", "button", "route", "yes", "sheet", "strip", "cut")
    }

    private fun send(word: String): SendAvailability = when (word) {
        "allowed" -> SendAvailability.Allowed
        "notJoined" -> SendAvailability.NotJoined
        "archived" -> SendAvailability.Archived
        "muted" -> SendAvailability.Muted
        "readOnly" -> SendAvailability.ReadOnly
        "keysLoading" -> SendAvailability.EncryptionRequired(EncryptionBlock.KEYS_LOADING)
        else -> RuleTable.unknown("send", word)
    }

    /** The files' objects of the list [name], each read by [read] to its end. */
    private fun <T> JsonMembers.each(name: String, read: JsonMembers.() -> T): List<T> =
        list(name).map { json -> JsonMembers(json, name).run { read().also { end() } } }

    private fun JsonMembers.names(name: String): List<String> =
        list(name).map { (it as? Json.Text ?: RuleTable.unknown(name, it)).value }

    private fun LocalizedText.arg(name: String): Any? = when (val v = args.firstOrNull { it.name == name }?.value) {
        null -> null
        is TextValue.Count -> v.value
        is TextValue.Text -> v.value
        else -> RuleTable.unknown("argument", v)
    }

    @Test
    fun thePlaceOfAPicture() = table.run("place") { case ->
        val box = ImageBox.of(case.longOrNull("width"), case.longOrNull("height"))
        (case.long("wide") to case.long("high")) to (box.widthDp.toLong() to box.heightDp.toLong())
    }

    @Test
    fun whatATapOnAFileDoes() = table.run("tap") { case ->
        val state = when (val word = case.text("state")) {
            "idle" -> DownloadState.Idle
            "running" -> DownloadState.Running(1, null)
            "done" -> DownloadState.Done(LocalFile("/f", null, 1))
            "failed" -> DownloadState.Failed(text("errors.timeout"))
            else -> RuleTable.unknown("state", word)
        }
        val url = "https://chat.example.com/file-upload/f/a".takeIf { case.bool("address") }
        RuleTable.entry<CardTap>(case.text("does")) to TapRules.card(RuleTable.entry(case.text("kind")), url, state, case.bool("there"))
    }

    @Test
    fun whatATapOnAPictureDoes() = table.run("picture") { case ->
        RuleTable.entry<PictureTap>(case.text("does")) to TapRules.picture(RuleTable.entry(case.text("shown")), case.bool("original"))
    }

    @Test
    fun theTypeAFileIsSentWith() = table.run("types") { case ->
        val sent = Staging.mime(case.textOrNull("given"))
        Triple(case.textOrNull("sent"), RuleTable.entry<SendKind>(case.text("kind")), case.bool("small")) to
            Triple(sent, Staging.kind(sent), Staging.thumbnail(sent))
    }

    @Test
    fun theNameAFileIsSentUnder() = table.run("names") { case ->
        val (type, extension) = case.textOrNull("type") to case.textOrNull("extension")
        case.text("sent") to Staging.name(case.textOrNull("given"), type) { asked -> extension.takeIf { asked == type } }
    }

    @Test
    fun whereAFileCanBeChosen() = table.run("button") { case ->
        val (upload, send) = RuleTable.entry<UploadAvailability>(case.text("upload")) to send(case.text("send"))
        (case.bool("shown") to case.bool("takesTap")) to
            AttachRules.shown(upload, send, case.bool("editing")).let { it to (it && AttachRules.takesTap(upload, send)) }
    }

    private fun route(word: String): FileRoute = when (word) {
        "plain" -> FileRoute.Plain
        "encrypted" -> FileRoute.Encrypted
        "plainInEncryptedRoom" -> FileRoute.PlainInEncryptedRoom
        else -> RuleTable.unknown("route", word)
    }

    @Test
    fun howAFileWouldGo() = table.run("route") { case ->
        val (goes, why) = case.text("goes") to case.textOrNull("why")
        if ((goes == "refused") != (why != null)) RuleTable.unknown("why of \"$goes\"", why)
        val encrypted = case.bool("encrypted")
        val key = if (encrypted) RoomKeyState.READY else RoomKeyState.OFF
        val encryption = RoomEncryption(encrypted, key, null, RuleTable.entry(case.text("sending")), filesEncrypted = case.bool("filesEncrypted"))
        val given = FileRoute.of(RuleTable.entry<UploadAvailability>(case.text("upload")), send(case.text("send")), encryption)
        (if (why != null) FileRoute.Refused(text(why)) else route(goes)) to given
    }

    @Test
    fun whatTheButtonSaysYesTo() = table.run("yes") { case ->
        val why = case.textOrNull("why")?.let { RuleTable.entry<UnencryptedReason>(it) }
        val sending = RuleTable.entry<SendEncryption>(case.text("sending"))
        val unencrypted = FileRoute.agreedBySend(route(case.text("goes")), why) != null
        val readable = unencrypted && FileRoute.readableBySend(why, sending)
        (case.bool("unencrypted") to case.bool("readable")) to (unencrypted to readable)
    }

    private class Item(val name: String, val unread: Boolean) : PickedItem {
        override fun describe() = PickedMeta(name, null, 3)

        override fun open(): InputStream = if (unread) throw IOException("gone") else ByteArray(3).inputStream()
    }

    private data class Sheet(val calls: List<Pair<String, String?>>, val stays: List<String>, val words: String, val refused: Boolean)

    /** The sheet with [files] and what `send_file` answers each, once Send has done its work. */
    private fun sheet(words: String, files: List<Pair<String, String>>): Sheet {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        val root = Files.createTempDirectory("files-table").toFile()
        val calls = CopyOnWriteArrayList<Pair<String, String?>>()
        try {
            val sheet = SendSheet(
                scope = scope,
                sendScope = scope,
                stage = { item, max, active -> Staging.stage(root, item, max, { null }, active) },
                send = { copy, text, _ ->
                    calls += copy.name to text
                    when (val answer = files.first { it.first == copy.name }.second) {
                        "taken" -> "id-${copy.name}"
                        "refused" -> throw FfiException.Refused(Refusal.FILE_TOO_LARGE)
                        "wordsRefused" -> throw FfiException.Refused(Refusal.COMMAND_NOT_SENT)
                        else -> RuleTable.unknown("answer", answer)
                    }
                },
                taken = { _, _ -> },
                problemOf = { e -> UploadText.of(ErrorText.info(e), null, null) },
                delete = { dir -> dir.deleteRecursively() },
                log = {},
            )
            sheet.add(files.map { (name, answer) -> Item(name, unread = answer == "unread") }, null)
            return runBlocking {
                sheet.state.await("copied") { st -> st.items.none { it.copying } }
                sheet.setText(words)
                sheet.send()
                val end = sheet.state.await("sent") { !it.sending }
                Sheet(calls.toList(), end.items.map { it.name }, end.text.trim(), end.textProblem != null)
            }
        } finally {
            scope.cancelAndAwait()
            root.deleteRecursively()
        }
    }

    @Test
    fun whatLeavesTheSheetAndWithWhichFileTheWordsGo() = table.run("sheet") { case ->
        val files = case.each("files") { text("file") to text("answer") }
        val calls = case.each("calls") { text("file") to textOrNull("words") }
        Sheet(calls, case.names("stays"), case.text("wordsLeft"), case.bool("wordsRefused")) to sheet(case.text("words"), files)
    }

    private fun error(word: String, refusal: String?): ErrorKind {
        if ((word == "refused") != (refusal != null)) RuleTable.unknown("refusal of \"$word\"", refusal)
        return when (word) {
            "refused" -> ErrorKind.Refused(RuleTable.entry<Refusal>(refusal!!))
            "network" -> ErrorKind.Network
            "timeout" -> ErrorKind.Timeout
            "invalidArgument" -> ErrorKind.InvalidArgument
            "encryptionRequired" -> ErrorKind.EncryptionRequired
            else -> RuleTable.unknown("error", word)
        }
    }

    private data class Line(val shows: String, val percent: Long?, val key: String?, val behind: String?)

    @Test
    fun theLinesOfFilesOnTheirWay() = table.run("strip") { case ->
        val (word, refusal) = case.textOrNull("error") to case.textOrNull("refusal")
        val state = when (val state = case.text("state")) {
            "waiting" -> UploadState.Waiting
            "uploading" -> UploadState.Uploading
            "failed" -> UploadState.Failed(ErrorInfo(error(word ?: RuleTable.unknown("error", null), refusal), null))
            else -> RuleTable.unknown("state", state)
        }
        if (state !is UploadState.Failed && (word ?: refusal) != null) RuleTable.unknown("error of \"$state\"", word)
        val row = UploadRow(
            "u", "a.pdf", case.long("size").toULong(), case.long("sent").toULong(), state,
            asks = case.bool("asks"), maybeSent = case.bool("maybeSent"),
        )
        val line = UploadStrip.lines(listOf(row), SendAvailability.Allowed, case.longOrNull("limit")).single()
        val shows = when {
            line.failed != null -> "failed"
            line.waiting -> "waiting"
            else -> "progress"
        }
        Line(case.text("shows"), case.longOrNull("percent"), case.textOrNull("key"), case.textOrNull("behind")) to
            Line(shows, line.progress?.let { (it * 100).toLong() }, line.failed?.sentence { "$it B" }?.key, line.maybe?.key)
    }

    @Test
    fun whatIsSaidOfFilesThatWereCutOff() = table.run("cut") { case ->
        val files = case.each("files") { CutUpload("rid", null, textOrNull("room"), textOrNull("file")) }
        val said = UploadTexts.cut(files)
        val rooms = said?.arg("rooms") ?: said?.arg("room")
        listOf(case.textOrNull("key"), case.longOrNull("count"), case.textOrNull("file"), case.textOrNull("rooms")) to
            listOf(said?.key, said?.arg("count"), said?.arg("file"), rooms)
    }

    /** Every sentence the table names is one of the app's. */
    @Test
    fun theSentencesAreTheApps() {
        val keys = listOf("route" to "why", "strip" to "key", "strip" to "behind", "cut" to "key").flatMap { (list, member) ->
            table.cases(list).mapNotNull { it.members.textOrNull(member) }
        }
        assertEquals(emptyList<String>(), keys.distinct().filterNot { it in L10nTable.keys })
    }
}
