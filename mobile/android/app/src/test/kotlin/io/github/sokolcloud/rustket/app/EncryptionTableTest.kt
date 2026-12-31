package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.Delivery
import io.github.sokolcloud.rustket.ffi.EncryptedBody
import io.github.sokolcloud.rustket.ffi.EncryptedMark
import io.github.sokolcloud.rustket.ffi.EncryptedReason
import io.github.sokolcloud.rustket.ffi.Encryption
import io.github.sokolcloud.rustket.ffi.EncryptionBlock
import io.github.sokolcloud.rustket.ffi.EncryptionFailure
import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.MessageBody
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.RoomEncryption
import io.github.sokolcloud.rustket.ffi.RoomKeyState
import io.github.sokolcloud.rustket.ffi.SendAvailability
import io.github.sokolcloud.rustket.ffi.SendEncryption
import io.github.sokolcloud.rustket.ffi.UnencryptedReason
import java.time.ZoneId
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Test

/**
 * End-to-end encryption's words and actions against `mobile/rules/encryption.json`, the table
 * they share with the iPhone app (docs/mobile.md, "Rule tables").
 */
class EncryptionTableTest {
    private val table by lazy {
        RuleTable("encryption.json", "account", "line", "mark", "question", "lock", "placeholder", "body", "tap")
    }

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)

    @After
    fun stop() = scope.cancel()

    /** The word of a state; `passphraseNeeded` and `failed` stand for each value they can have. */
    private fun states(word: String): List<Encryption> = when (word) {
        "off" -> listOf(Encryption.Off)
        "loading" -> listOf(Encryption.Loading)
        "passphraseNeeded" -> listOf(Encryption.PassphraseNeeded(false), Encryption.PassphraseNeeded(true))
        "passphraseToSave" -> listOf(Encryption.PassphraseToSave)
        "ready" -> listOf(Encryption.Ready)
        "readOnly" -> listOf(Encryption.ReadOnly)
        "failed" -> EncryptionFailure.entries.flatMap { f -> listOf(false, true).map { Encryption.Failed(f, it) } }
        else -> RuleTable.unknown("state", word)
    }

    private val stateWords = listOf("off", "loading", "passphraseNeeded", "passphraseToSave", "ready", "readOnly", "failed")

    private fun states(json: Json): List<Encryption> = when (json) {
        is Json.Text -> if (json.value == "failed") RuleTable.unknown("state without its failure", json) else states(json.value)
        else -> {
            val (word, failed) = RuleTable.tagged(json, "state")
            if (word != "failed") RuleTable.unknown("state", word)
            JsonMembers(failed, word).run {
                listOf(Encryption.Failed(RuleTable.entry(text("failure")), bool("retrying"))).also { end() }
            }
        }
    }

    private fun opens(word: String?): EncryptionOpen? = word?.let { RuleTable.entry<EncryptionOpen>(it) }

    /** What [rule] gives for each of [states]: one answer. */
    private fun <T> one(states: List<Encryption>, rule: (Encryption) -> T): T = states.map(rule).distinct().single()

    private fun <T> both(vararg other: List<T>): List<List<T>> =
        other.fold(listOf(emptyList())) { all, next -> all.flatMap { a -> next.map { a + it } } }

    private val yesNo = listOf(false, true)

    /** Every case stands in the table once: [wanted], each written as the members [read] takes. */
    private fun holds(list: String, wanted: List<List<Any?>>, read: JsonMembers.() -> List<Any?>) {
        val held = table.cases(list).map { it.members.read() }
        assertEquals("$list: a case twice", held.size, held.toSet().size)
        assertEquals(list, wanted.toSet(), held.toSet())
    }

    @Test
    fun theAccountsRowAndBanner() = table.run("account") { case ->
        val states = states(case.value("state"))
        val (later, ours) = case.bool("laterTapped") to case.bool("ourRetry")
        val banner = case.value("banner").takeIf { it !is Json.Null }?.let { json ->
            JsonMembers(json, "banner").run {
                listOf(text("text"), textOrNull("detail"), textOrNull("action"), bool("takesTap"), bool("later")).also { end() }
            }
        }
        listOf(case.text("words"), banner, opens(case.textOrNull("opens"))) to one(states) { e ->
            val b = EncryptionRules.banner(e, hidden = later, retryInFlight = ours)
            listOf(
                EncryptionRules.stateText(e).key,
                b?.let { listOf(it.text.key, it.detail?.key, it.action?.key, it.action != null && it.actionEnabled, it.later) },
                EncryptionRules.opens(e),
            )
        }
    }

    @Test
    fun theLineOfTheComposer() = table.run("line") { case ->
        val block = RuleTable.entry<EncryptionBlock>(case.text("block"))
        val held = case.bool("held")
        listOf(case.textOrNull("words"), case.textOrNull("action"), opens(case.textOrNull("opens")), held) to one(states(case.text("state"))) { e ->
            val line = EncryptionRules.composer(block, e)
            listOf(line?.text?.key, line?.action?.key, line?.opens, EncryptionRules.held(SendAvailability.EncryptionRequired(block)))
        }
    }

    @Test
    fun theMarkOfTheFieldAndItsEmptyWords() = table.run("mark") { case ->
        val sending = RuleTable.entry<SendEncryption>(case.text("sending"))
        val mark = EncryptionRules.sendingMark(sending, case.bool("editing"), case.bool("held"))
        listOf(case.textOrNull("mark"), case.textOrNull("words"), case.text("emptyRoom"), case.text("emptyThread")) to listOf(
            mark?.let { if (it.encrypted) "closed" else "open" },
            mark?.text?.key,
            EncryptionRules.fieldHint(sending, "general", thread = false).key,
            EncryptionRules.fieldHint(sending, "general", thread = true).key,
        )
    }

    @Test
    fun theQuestion() = table.run("question") { case ->
        val why = RuleTable.entry<UnencryptedReason>(case.text("why"))
        val q = EncryptionRules.question(SendAvailability.AskUnencrypted(why, case.bool("keyLocked")))
        Triple(why, case.text("words"), case.textOrNull("help")) to Triple(q?.why, q?.text?.key, q?.help?.key)
    }

    @Test
    fun theLockOfARow() = table.run("lock") { case ->
        val row = message("m", 1).copy(
            encrypted = case.textOrNull("encrypted")?.let { RuleTable.entry<EncryptedMark>(it) },
            openLock = case.bool("openLock"),
        )
        val lock = EncryptionRules.lock(row)
        Triple(case.textOrNull("lock")?.let { RuleTable.entry<RowLock>(it) }, case.textOrNull("words"), case.textOrNull("note")) to
            Triple(lock, lock?.let(EncryptionRules::lockLabel)?.key, EncryptionRules.note(row)?.key)
    }

    @Test
    fun whatStandsForAnUnreadMessage() = table.run("placeholder") { case ->
        val reason = RuleTable.entry<EncryptedReason>(case.text("reason"))
        val explained = case.bool("explained")
        val key = case.textOrNull("key")?.let { RuleTable.entry<RoomKeyState>(it) }
        (case.text("words") to case.bool("opensUnlock")) to one(states(case.text("state"))) {
            EncryptionRules.placeholder(reason, EncryptionRules.hiddenWords(it, key, explained)).key to
                EncryptionRules.placeholderOpens(MessageBody.Encrypted(reason), it)
        }
    }

    @Test
    fun theBodyOfTheRoom() = table.run("body") { case ->
        val body = case.textOrNull("body")?.let { RuleTable.entry<EncryptedBody>(it) }
        val shows = case.value("shows").takeIf { it !is Json.Null }?.let { json ->
            JsonMembers(json, "shows").run {
                listOf(text("title"), text("words"), textOrNull("action"), opens(textOrNull("opens"))).also { end() }
            }
        }
        val given = EncryptionRules.body(RoomEncryption(true, RoomKeyState.READY, body, SendEncryption.OFF), "Room")
        shows to given?.let { listOf(it.title.key, it.text.key, it.action?.key, it.opens) }
    }

    /** Through a room whose handle answers as the facade does: refused only where the app asked for it. */
    @Test
    fun aTextTappedAsEncryptedNeverGoesOutReadable() = table.run("tap") { case ->
        val lock = case.textOrNull("lock")
        val sending = when (lock) {
            "closed" -> SendEncryption.ENCRYPTED
            "open" -> SendEncryption.NOT_ENCRYPTED
            null -> SendEncryption.OFF
            else -> RuleTable.unknown("lock", lock)
        }
        val readable = when (val now = case.text("now")) {
            "encrypted" -> false
            "readable" -> true
            else -> RuleTable.unknown("now", now)
        }
        val then = case.text("then").also { if (it != "sent" && it != "back") RuleTable.unknown("then", it) }
        val (went, said) = when (val tapped = case.text("tapped")) {
            "send" -> tap(sending, readable, retry = false)
            "retry" -> tap(sending, readable, retry = true)
            else -> RuleTable.unknown("tapped", tapped)
        }
        (then to case.textOrNull("words")) to ((if (went) "sent" else "back") to said?.key)
    }

    private fun tap(sending: SendEncryption, readable: Boolean, retry: Boolean): Pair<Boolean, LocalizedText?> = runBlocking {
        val room = FakeRoom()
        var refused = false
        room.goesReadable = { onlyEncrypted ->
            refused = readable && onlyEncrypted
            if (refused) throw FfiException.Refused(Refusal.ENCRYPTION_CHANGED)
        }
        val posted = CopyOnWriteArrayList<LocalizedText>()
        val s = RoomSession(
            OpenRoom("S", "R"), CoroutineScope(scope.coroutineContext + SupervisorJob()), scope,
            { room.observer = it; room }, { ZoneId.of("UTC") }, { posted += it }, {},
        )
        s.start { true }
        s.phase.await("open") { it == RoomPhase.Open }
        val failed = message("m", 1, delivery = Delivery.Failed(ErrorInfo(ErrorKind.Network, null)))
        val base = timeline(failed)
        val shown = base.copy(header = base.header.copy(encryption = RoomEncryption(true, RoomKeyState.READY, null, sending)))
        room.publish(shown)
        s.view.await("the row") { it.messages == 1 }
        val sealed = EncryptionRules.sealed(shown.header)
        val said = if (retry) {
            s.retrySend("m", sealed)
            s.retrying.await("answered") { it.isEmpty() }
            posted.singleOrNull()
        } else {
            val c = Composer()
            c.type("sloeberry")
            s.send(c, shown.header.send, sealed = sealed)
            val after = c.state.await("answered") { !it.sending }
            assertEquals(if (refused) "sloeberry" else "", after.text)
            after.error
        }
        s.close()
        !refused to said
    }

    @Test
    fun theTableHoldsEveryCase() {
        val failures = both(EncryptionFailure.entries.toList<Any>(), yesNo).map { (f, r) -> Encryption.Failed(f as EncryptionFailure, r as Boolean) }
        val accounts = (stateWords - "failed").map { states(it) } + failures.map { listOf(it) }
        holds("account", both<Any?>(accounts, yesNo, yesNo)) { listOf(states(value("state")), bool("laterTapped"), bool("ourRetry")) }
        holds("line", both<Any?>(EncryptionBlock.entries, stateWords)) { listOf(RuleTable.entry<EncryptionBlock>(text("block")), text("state")) }
        // Beside a block the header's `sending` is `off`.
        val sendings = SendEncryption.entries.map { it to false } + (SendEncryption.OFF to true)
        holds("mark", both<Any?>(sendings, yesNo)) { listOf(RuleTable.entry<SendEncryption>(text("sending")) to bool("held"), bool("editing")) }
        holds("question", both<Any?>(UnencryptedReason.entries, yesNo)) { listOf(RuleTable.entry<UnencryptedReason>(text("why")), bool("keyLocked")) }
        holds("lock", both(EncryptedMark.entries + null, yesNo)) {
            listOf(textOrNull("encrypted")?.let { RuleTable.entry<EncryptedMark>(it) }, bool("openLock"))
        }
        holds("placeholder", both<Any?>(EncryptedReason.entries, yesNo, stateWords, RoomKeyState.entries + null)) {
            listOf(RuleTable.entry<EncryptedReason>(text("reason")), bool("explained"), text("state"), textOrNull("key")?.let { RuleTable.entry<RoomKeyState>(it) })
        }
        holds("body", both(EncryptedBody.entries + null)) { listOf(textOrNull("body")?.let { RuleTable.entry<EncryptedBody>(it) }) }
        holds("tap", both(listOf("send", "retry"), listOf("closed", "open", null), listOf("encrypted", "readable"))) {
            listOf(text("tapped"), textOrNull("lock"), text("now"))
        }
    }
}
