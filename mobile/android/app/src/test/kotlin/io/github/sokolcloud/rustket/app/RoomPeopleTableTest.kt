package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.AuthRejection
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.FindResults
import io.github.sokolcloud.rustket.ffi.FoundPerson
import io.github.sokolcloud.rustket.ffi.FoundRoom
import io.github.sokolcloud.rustket.ffi.InviteFailure
import io.github.sokolcloud.rustket.ffi.InviteOutcome
import io.github.sokolcloud.rustket.ffi.InviteStop
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.MembersPage
import io.github.sokolcloud.rustket.ffi.PresenceStatus
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.RoomSettings
import io.github.sokolcloud.rustket.ffi.RoomSettingsChanges
import io.github.sokolcloud.rustket.ffi.SettingLocks
import io.github.sokolcloud.rustket.ffi.StorageFailure
import io.github.sokolcloud.rustket.ffi.TextValue
import io.github.sokolcloud.rustket.ffi.UserRow
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/** Sentences and errors as `room-people.json` and `own-account.json` write them. */
internal object RuleEnds {
    /** Every kind of error that a plain word names, without further detail. */
    private val plain: Map<String, FfiException> = listOf(
        FfiException.Internal(""), FfiException.InvalidArgument(""), FfiException.Unsupported(""), FfiException.NotInitialized(""),
        FfiException.InvalidUrl(""), FfiException.Network(""), FfiException.Timeout(), FfiException.Certificate(null), FfiException.Tls(""),
        FfiException.NotRocketChat(), FfiException.Unauthorized(AuthRejection.OTHER), FfiException.TwoFactorInvalid(), FfiException.Server("HTTP 500"),
        FfiException.NoLoginInProgress(), FfiException.NotSignedIn(), FfiException.NotConnected(), FfiException.UnknownServer(),
        FfiException.UnknownRoom(), FfiException.ServerExists("s"), FfiException.EncryptionRequired(), FfiException.MessageTooLong(5_000u),
        FfiException.Cancelled(), FfiException.AccountStopped(), FfiException.CleartextNotAllowed(""), FfiException.Storage(StorageFailure.OTHER),
    ).associateBy { RuleTable.word(it.javaClass.simpleName) }

    fun error(json: Json): FfiException {
        if (json is Json.Text) return plain[json.value] ?: RuleTable.unknown("error", json.value)
        val (what, of) = RuleTable.tagged(json, "error")
        return when {
            what == "refused" && of is Json.Text -> FfiException.Refused(RuleTable.entry<Refusal>(of.value))
            what == "unauthorized" && of is Json.Text -> FfiException.Unauthorized(RuleTable.entry<AuthRejection>(of.value))
            what == "rateLimited" && of is Json.Null -> FfiException.RateLimited(null)
            what == "rateLimited" && of is Json.Number -> FfiException.RateLimited(of.text.toULongOrNull() ?: RuleTable.unknown(what, of.text))
            else -> RuleTable.unknown("error", json)
        }
    }

    /** The errors of a case: one end for each of them; none: null, it was done. */
    fun errors(case: JsonMembers): List<FfiException?> = case.list("errors").map(::error).ifEmpty { listOf(null) }

    /** What [end] gives for [ends], which is the same for each of them. */
    fun <T> same(ends: List<FfiException?>, end: (FfiException?) -> T): T {
        val first = end(ends.first())
        for (e in ends) assertEquals("$e", first, end(e))
        return first
    }

    /**
     * The errors of [list], in the cases that [of] takes, hold every kind, a wait and none; each
     * refusal that stands in none of them gives what [usual] does, with its own usual sentence.
     */
    fun assertEvery(
        table: RuleTable,
        list: String,
        usual: Refusal = Refusal.OTHER,
        of: (JsonMembers) -> Boolean = { true },
        end: (FfiException) -> Any?,
    ) {
        val held = table.cases(list).filter { of(it.members) }.flatMap { errors(it.members) }.filterNotNull()
        val kinds = ErrorKind::class.java.declaredClasses.filter { ErrorKind::class.java.isAssignableFrom(it) }.map { it.simpleName }.toSet()
        assertEquals("$list: every kind of error", kinds, held.map { it.javaClass.simpleName }.toSet())
        assertEquals("$list: a wait and none", 2, held.filterIsInstance<FfiException.RateLimited>().map { it.retryAfterMs == null }.toSet().size)
        val refusals = held.filterIsInstance<FfiException.Refused>().map { it.refusal }.toSet()
        assertTrue("$list: $usual and ${Refusal.OTHER}", setOf(usual, Refusal.OTHER).all { it in refusals })
        val other = end(FfiException.Refused(usual)).toString()
        for (r in Refusal.entries - refusals) {
            assertEquals("$list: $r", other.replace(ErrorText.refusal(usual, null).key, ErrorText.refusal(r, null).key), end(FfiException.Refused(r)).toString())
        }
    }

    private fun args(t: LocalizedText): Json = Json.Object(
        t.args.associate { arg ->
            arg.name to when (val v = arg.value) {
                is TextValue.Localized -> Json.Object(mapOf(v.value.key to args(v.value)))
                is TextValue.Count -> Json.Number(v.value.toString())
                is TextValue.Text -> Json.Text(v.value)
            }
        },
    )

    /** [t] as a table writes it: its key, or an object of the key and its arguments when it has some. */
    fun written(t: LocalizedText?): Json {
        if (t == null) return Json.Null
        assertResolvable(t)
        return if (t.args.isEmpty()) Json.Text(t.key) else Json.Object(mapOf(t.key to args(t)))
    }

    /** An object that holds only some of the members [known], each read by [read]. */
    fun <T> some(json: Json, what: String, known: Collection<String>, read: (String, Json) -> T): Map<String, T> {
        val members = (json as? Json.Object ?: RuleTable.unknown(what, json)).members
        return members.mapValues { (name, v) -> if (name in known) read(name, v) else RuleTable.unknown(what, name) }
    }

    fun text(json: Json): String = (json as? Json.Text ?: RuleTable.unknown("text", json)).value

    fun texts(case: JsonMembers, name: String): List<String> = case.list(name).map(::text)
}

/** The object [name] read by [read] to its end; null for `null`. */
internal fun <T> JsonMembers.objectOrNull(name: String, read: JsonMembers.() -> T): T? {
    val json = value(name)
    return if (json is Json.Null) null else JsonMembers(json, name).run { read().also { end() } }
}

internal fun <T> JsonMembers.objectOf(name: String, read: JsonMembers.() -> T): T = objectOrNull(name, read) ?: RuleTable.unknown(name, null)

internal fun <T> JsonMembers.objects(name: String, read: JsonMembers.() -> T): List<T> =
    list(name).map { JsonMembers(it, name).run { read().also { end() } } }

/**
 * A room's members, adding people, the invite link and the room's settings against
 * `mobile/rules/room-people.json`, the table they share with the iPhone app (docs/mobile.md,
 * "Rule tables"). Where a model decides, the model itself is asked, on a dispatcher that runs
 * everything at once: no test waits.
 */
class RoomPeopleTableTest {
    private val table by lazy(::read)

    private fun read() = RuleTable(
        "room-people.json", "members", "asks", "membersFailure", "people", "pick", "outcome", "stopped", "noOutcome", "tries", "link",
        "linkFailure", "form", "limit", "save", "question", "leave", "saveEnd", "kept",
    )

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)

    @After
    fun stop() = scope.cancel()

    private val key = OpenRoom("srv", "R")

    private fun child() = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)

    // The members

    @Test
    fun theTitleAndTheEmptyList() = table.run("members") { case ->
        val state = PagedState<Any>(asked = case.text("asked"), filter = case.bool("online"), fixed = true)
        (case.value("title") to case.value("nothing")) to
            (RuleEnds.written(MembersRules.title(case.longOrNull("total")?.toULong())) to RuleEnds.written(MembersRules.nothing(state)))
    }

    private data class Ask(val text: String, val online: Boolean, val offset: Long)

    @Test
    fun whatTheListAsksFor() = table.run("asks") { case ->
        val asked = ArrayList<Ask>()
        val m = Members(key, scope, 0, { q ->
            asked += Ask(q.text, q.onlineOnly, q.offset.toLong())
            MembersPage(listOf(memberRow("u${q.offset}")), 60u, if (q.offset < 50u) q.offset + 25u else null)
        }, {})
        for (step in case.list("steps")) {
            if (step is Json.Text) {
                when (step.value) {
                    "end" -> m.reachedEnd()
                    "refresh" -> m.refresh()
                    else -> RuleTable.unknown("step", step.value)
                }
                continue
            }
            val (what, of) = RuleTable.tagged(step, "step")
            when {
                what == "type" && of is Json.Text -> m.type(of.value)
                what == "online" && of is Json.Bool -> m.filter(of.value)
                else -> RuleTable.unknown("step", step)
            }
        }
        case.objects("asks") { Ask(text("text"), bool("online"), long("offset")) } to asked
    }

    @Test
    fun whyTheMembersCannotBeRead() {
        table.run("membersFailure") { case ->
            val ends = RuleEnds.errors(case)
            (case.value("says") to case.bool("retry")) to RuleEnds.same(ends) { MembersRules.failure(it!!).run { RuleEnds.written(text) to retry } }
        }
        // Everything else is as in a room's search (message-search.json).
        for (r in Refusal.entries - Refusal.NOT_ALLOWED) {
            assertEquals(r.name, MessageSearchRules.failure(FfiException.Refused(r)), MembersRules.failure(FfiException.Refused(r)))
        }
    }

    // Choosing people

    private data class Offer(val username: String, val title: String, val chosen: Boolean)

    @Test
    fun thePeopleOffered() = table.run("people") { case ->
        val me = case.textOrNull("me")
        val typed = case.text("typed")
        val find = case.objectOf("find") {
            val answer = objectOrNull("answer") {
                val people = objects("people") {
                    val u = text("username")
                    FoundPerson(UserRow("id-$u", u, textOrNull("name"), "https://chat.example.com/avatar/x", PresenceStatus.ONLINE), null)
                }
                val rooms = objects("rooms") {
                    FoundRoom("r", RuleTable.roomKind(text("kind")), text("title"), text("roomName"), "https://chat.example.com/avatar/x", true, false, false)
                }
                FindResults(rooms, people, true, null)
            }
            FindState(text("text"), answer, bool("asking"), bool("partial"), bool("canRetry"))
        }
        val chosen = RuleEnds.texts(case, "chosen").map { Chosen(it, it) }
        val wanted: List<Any> = case.list("shows").map { json ->
            if (json is Json.Text) {
                if (json.value == "asking" || json.value == "nothing") json.value else RuleTable.unknown("line", json.value)
            } else {
                val (what, of) = RuleTable.tagged(json, "line")
                when {
                    what == "person" -> JsonMembers(of, what).run { Offer(text("username"), text("title"), bool("chosen")).also { end() } }
                    what == "partial" && of is Json.Bool -> what to of.value
                    else -> RuleTable.unknown("line", json)
                }
            }
        }
        wanted to PickerLines.of(find, typed, chosen, me).map { line ->
            when (line) {
                is PickerItem.Person -> Offer(line.row.person.username, line.row.person.title, line.row.chosen)
                is PickerItem.Partial -> "partial" to line.canRetry
                PickerItem.Asking -> "asking"
                PickerItem.Nothing -> "nothing"
            }
        }
    }

    private fun adding(invite: suspend (List<String>) -> InviteOutcome, again: () -> Unit = {}, sleep: suspend (Long) -> Unit = {}) = AddPeopleModel(
        key, child(), 0, { results() }, {}, me = { "me" }, invite = invite, actionScope = scope, post = {}, membersChanged = again, sleep = sleep,
    )

    @Test
    fun howManyCanBeChosen() = table.run("pick") { case ->
        val picker = adding({ error("not asked") }).picker
        val before = case.long("before").toInt()
        for (i in 1..before) assertTrue(picker.choose(Chosen("u$i", "u$i")))
        for (u in RuleEnds.texts(case, "taps")) picker.toggle(Chosen(u, u))
        val now = picker.chosen.value.map { it.username }
        Triple(case.long("chosen"), RuleEnds.texts(case, "last"), case.bool("full")) to
            Triple(now.size.toLong(), now.takeLast(2), picker.full)
    }

    // How adding them ended

    private fun JsonMembers.stop(): InviteStop? = objectOrNull("stopped") {
        InviteStop(ErrorText.info(RuleEnds.error(value("error"))), textOrNull("unsure"), RuleEnds.texts(this, "notTried"))
    }

    private fun JsonMembers.answer() = InviteOutcome(
        RuleEnds.texts(this, "added"), objects("failed") { InviteFailure(text("username"), RuleTable.entry(text("refusal"))) }, stop(),
    )

    @Test
    fun whatTheOutcomeShows() {
        val refusals = HashSet<Refusal>()
        table.run("outcome") { case ->
            val chosen = case.objects("chosen") { Chosen(text("username"), text("title")) }
            val answer = case.objectOf("answer") { answer() }
            refusals += answer.failed.map { it.refusal }
            val report = InviteRules.report(answer, chosen)
            assertEquals("the same sentence once the screen is left", InviteRules.summary(report), InviteRules.away(report, null, chosen.size))
            val wanted = case.objectOf("shows") {
                listOf(
                    value("says"), RuleEnds.texts(this, "added"), objects("failed") { text("title") to value("why") }, value("stopped"),
                    textOrNull("unsure"), RuleEnds.texts(this, "notTried"), longOrNull("waitMs"), bool("membersAgain"),
                )
            }
            wanted to report.run {
                listOf(
                    RuleEnds.written(InviteRules.summary(this)), added.map { it.title }, failed.map { (who, why) -> who.title to RuleEnds.written(why) },
                    RuleEnds.written(stopped), unsure?.title, notTried.map { it.title }, waitMs, InviteRules.changedMembers(this),
                )
            }
        }
        assertEquals("the refusals of a name", setOf(Refusal.UNKNOWN_USER, Refusal.NOT_ALLOWED, Refusal.OTHER), refusals)
        for (r in Refusal.entries - refusals) assertEquals(r.name, InviteRules.refusal(Refusal.OTHER), InviteRules.refusal(r))
    }

    @Test
    fun whyItStopped() {
        fun why(e: FfiException) = RuleEnds.written(InviteRules.why(ErrorText.info(e))) to InviteRules.waitMs(ErrorText.info(e))
        table.run("stopped") { case ->
            val ends = RuleEnds.errors(case)
            (case.value("why") to case.longOrNull("waitMs")) to RuleEnds.same(ends) { why(it!!) }
        }
        RuleEnds.assertEvery(read(), "stopped", end = ::why)
    }

    @Test
    fun anErrorInPlaceOfAnOutcome() {
        fun end(e: FfiException) = RuleEnds.written(InviteRules.away(null, e, 3)) to InviteRules.unsureError(e)
        table.run("noOutcome") { case ->
            val ends = RuleEnds.errors(case)
            (case.value("says") to case.bool("membersAgain")) to RuleEnds.same(ends) { end(it!!) }
        }
        RuleEnds.assertEvery(read(), "noOutcome", end = ::end)
    }

    private data class Add(val sends: List<String>?, val chosen: List<String>, val notTried: List<String>, val waitLine: Json)

    @Test
    fun addAndTryAgain() = table.run("tries") { case ->
        var sent: List<String>? = null
        var answer = CompletableDeferred<InviteOutcome>()
        val waits = ArrayDeque<Pair<Long, CompletableDeferred<Unit>>>()
        val m = adding(
            {
                assertEquals("one call at a time", null, sent)
                sent = it
                answer.await()
            },
            sleep = { ms -> CompletableDeferred<Unit>().let { gate -> waits.addLast(ms to gate); gate.await() } },
        )
        val steps = case.objects("steps") {
            sent = null
            val step = value("step")
            if (step is Json.Text) {
                when (step.value) {
                    "add" -> m.add()
                    "tryAgain" -> m.tryAgain()
                    else -> RuleTable.unknown("step", step.value)
                }
            } else {
                val (what, of) = RuleTable.tagged(step, "step")
                when {
                    what == "choose" && of is Json.Array -> for (u in of.items.map(RuleEnds::text)) assertTrue(u, m.picker.choose(Chosen(u, u)))
                    what == "answers" -> answer.also { answer = CompletableDeferred() }.complete(JsonMembers(of, what).run { answer().also { end() } })
                    what == "fails" -> answer.also { answer = CompletableDeferred() }.completeExceptionally(RuleEnds.error(of))
                    what == "passes" && of is Json.Number -> {
                        var left = of.text.toLong()
                        while (left > 0) {
                            val (ms, gate) = waits.removeFirst()
                            assertTrue("whole seconds, or all that is left", ms <= left)
                            left -= ms
                            gate.complete(Unit)
                        }
                    }
                    else -> RuleTable.unknown("step", step)
                }
            }
            val wanted = Add(
                value("sends").takeIf { it !is Json.Null }?.let { (it as? Json.Array ?: RuleTable.unknown("sends", it)).items.map(RuleEnds::text) },
                RuleEnds.texts(this, "chosen"), RuleEnds.texts(this, "notTried"), value("waitLine"),
            )
            val s = m.state.value
            wanted to Add(
                sent, m.picker.chosen.value.map { it.username }, s.report?.notTried.orEmpty().map { it.username },
                RuleEnds.written(s.waitLeftMs.takeIf { it > 0 }?.let(InviteRules::waitLine)),
            )
        }
        m.close()
        steps.map { it.first } to steps.map { it.second }
    }

    // The invite link

    @Test
    fun theLinksLine() = table.run("link") { case ->
        val expires = case.textOrNull("expires")
        val link = ShownLink("https://chat.example.com/invite/abc", expires?.let { 1L }, case.longOrNull("usesLeft")?.toULong())
        case.value("says") to RuleEnds.written(InviteLinkRules.caption(link) { expires!! })
    }

    @Test
    fun whyThereIsNoLink() {
        fun end(e: FfiException) = RuleEnds.written(InviteLinkRules.failure(e))
        table.run("linkFailure") { case -> RuleEnds.errors(case).let { ends -> case.value("says") to RuleEnds.same(ends) { end(it!!) } } }
        RuleEnds.assertEvery(read(), "linkFailure", end = ::end)
    }

    // The settings

    private val words = SettingField.entries.map { RuleTable.word(it.name) }

    private fun field(word: String) = RuleTable.entry<SettingField>(word)

    private fun value(name: String, json: Json): Any = when {
        field(name) < SettingField.PRIVATE && json is Json.Text -> json.value
        field(name) >= SettingField.PRIVATE && json is Json.Bool -> json.value
        else -> RuleTable.unknown(name, json)
    }

    /** Some of the fields with their values, in their order. */
    private fun JsonMembers.some(name: String): Map<String, Any> = RuleEnds.some(value(name), name, words, ::value)

    private fun JsonMembers.values(name: String): SettingsValues = objectOf(name) {
        SettingsValues(
            text("name"), text("topic"), text("announcement"), text("description"), bool("private"), bool("readOnly"), bool("reactWhenReadOnly"),
            bool("hideSystemMessages"),
        )
    }

    private fun record(v: SettingsValues, locked: List<String> = emptyList()): RoomSettings {
        val on = locked.map(::field).toSet()
        fun lock(f: SettingField) = f in on
        return RoomSettings(
            v.name, v.topic, v.announcement, v.description, v.private, v.readOnly, v.reactWhenReadOnly, v.hideSystemMessages,
            SettingLocks(
                lock(SettingField.NAME), lock(SettingField.TOPIC), lock(SettingField.ANNOUNCEMENT), lock(SettingField.DESCRIPTION),
                lock(SettingField.PRIVATE), lock(SettingField.READ_ONLY), lock(SettingField.REACT_WHEN_READ_ONLY), lock(SettingField.HIDE_SYSTEM_MESSAGES),
            ),
        )
    }

    private fun edits(of: Map<String, Any>) = SettingsEdits(
        of["name"] as String?, of["topic"] as String?, of["announcement"] as String?, of["description"] as String?, of["private"] as Boolean?,
        of["readOnly"] as Boolean?, of["reactWhenReadOnly"] as Boolean?, of["hideSystemMessages"] as Boolean?,
    )

    private fun sent(c: RoomSettingsChanges): Map<String, Any> = listOf(
        "name" to c.name, "topic" to c.topic, "announcement" to c.announcement, "description" to c.description, "private" to c.private,
        "readOnly" to c.readOnly, "reactWhenReadOnly" to c.reactWhenReadOnly, "hideSystemMessages" to c.hideSystemMessages,
    ).mapNotNull { (name, v) -> v?.let { name to it } }.toMap()

    private fun RoomSettingsForm.change(typed: Map<String, Any>) {
        for ((name, v) in typed) {
            when (field(name)) {
                SettingField.NAME -> name(v as String)
                SettingField.TOPIC -> topic(v as String)
                SettingField.ANNOUNCEMENT -> announcement(v as String)
                SettingField.DESCRIPTION -> description(v as String)
                SettingField.PRIVATE -> private(v as Boolean)
                SettingField.READ_ONLY -> readOnly(v as Boolean)
                SettingField.REACT_WHEN_READ_ONLY -> reactWhenReadOnly(v as Boolean)
                SettingField.HIDE_SYSTEM_MESSAGES -> hideSystemMessages(v as Boolean)
            }
        }
    }

    private fun form(
        record: RoomSettings,
        start: SettingsEdits = SettingsEdits(),
        read: suspend () -> RoomSettings = { record },
        again: suspend () -> RoomSettings = { record },
        save: suspend (RoomSettingsChanges) -> Unit = {},
    ) = RoomSettingsForm(key, child(), read, again, save, {}, actionScope = scope, start = start)

    @Test
    fun theFormAndWhatItSends() {
        val locked = HashSet<String>()
        table.run("form") { case ->
            val locks = RuleEnds.texts(case, "locked").also { locked += it }
            val f = form(record(case.values("room"), locks), start = edits(case.some("restored")))
            f.change(case.some("typed"))
            val s = f.state.value
            val now = s.values!!
            listOf(case.values("shows"), case.some("sends"), case.bool("reactShown"), case.bool("save")) to
                listOf(now, sent(SettingsRules.changes(s.edits)), SettingsRules.reactShown(now), SettingsRules.canSave(s))
        }
        assertEquals("every field locked", words.toSet(), locked)
    }

    @Test
    fun howLongATextMayBe() {
        val held = table.cases("limit").map { case ->
            val name = case.members.text("field")
            val max = case.members.long("max").toInt()
            case.members.end()
            val f = form(roomSettings())
            // Characters, not UTF-16 units: an emoji is one.
            f.change(mapOf(name to "😀".repeat(max) + "x"))
            assertEquals(name, "😀".repeat(max), sent(SettingsRules.changes(f.state.value.edits))[name])
            name
        }
        assertEquals("every text", words.take(4), held)
    }

    @Test
    fun whetherSaveTakesATap() = table.run("save") { case ->
        val room = roomSettings(topic = "Tea")
        val s = SettingsState(
            record = room, values = SettingsValues.of(room).let { if (case.bool("differs")) it.copy(topic = "Coffee") else it },
            busy = case.bool("busy"), saved = case.bool("saved"), asking = case.textOrNull("asking")?.let { RuleTable.entry<SettingsAsk>(it) },
        )
        (case.bool("on") to case.bool("takesTap")) to (SettingsRules.offersSave(s) to SettingsRules.canSave(s))
    }

    @Test
    fun whatIsAskedBeforeASave() = table.run("question") { case ->
        val sent = ArrayList<Map<String, Any>>()
        val f = form(roomSettings(private = case.bool("private")), save = { sent += sent(it) })
        f.change(case.some("typed"))
        val before = f.state.value.edits
        f.save()
        val asks = f.state.value.asking
        if (asks != null) {
            assertTrue("nothing goes before the answer", sent.isEmpty())
            f.confirm(false)
            assertEquals("\"no\" sends nothing and keeps the form", before to true, f.state.value.edits to sent.isEmpty())
            f.save()
            f.confirm(true)
        }
        (case.textOrNull("asks") to listOf(case.some("sends"))) to (asks?.let { RuleTable.word(it.name) } to sent)
    }

    @Test
    fun leavingTheForm() = table.run("leave") { case ->
        val never = CompletableDeferred<RoomSettings>()
        val state = case.text("state")
        val room = roomSettings(topic = "Tea")
        val typed = case.bool("differs")
        val f = when (state) {
            "reading" -> form(room, start = if (typed) SettingsEdits(topic = "Coffee") else SettingsEdits(), read = { never.await() })
            "open" -> form(room)
            "saving" -> form(room, save = { never.await() })
            "saved" -> form(room)
            else -> RuleTable.unknown("state", state)
        }
        if (typed) f.topic("Coffee")
        if (state == "saving" || state == "saved") f.save()
        val stays = f.holdLeave()
        val given = if (f.state.value.asking == SettingsAsk.DISCARD) "asks" else if (stays) "stays" else "closes"
        assertEquals("the question keeps the form", given != "closes", stays)
        case.text("then") to given
    }

    private fun saveEnd(sends: Map<String, Any>, e: Throwable?) = SettingsRules.outcome(edits(sends), e).run {
        listOf(RuleTable.word(kind.name), RuleEnds.written(line), underName)
    }

    @Test
    fun whatTheEndOfASaveSays() {
        table.run("saveEnd") { case ->
            val sends = case.some("sends")
            val ends = RuleEnds.errors(case)
            listOf(case.text("end"), case.value("says"), case.bool("atName")) to RuleEnds.same(ends) { saveEnd(sends, it) }
        }
        for (name in listOf(true, false)) {
            val sends = if (name) mapOf("name" to "x") else mapOf("topic" to "x")
            RuleEnds.assertEvery(read(), "saveEnd", of = { ("name" in it.some("sends")) == name }) { saveEnd(sends, it) }
        }
    }

    @Test
    fun whatTheFormKeepsAfterASave() = table.run("kept") { case ->
        val before = record(case.values("room"))
        val now = case.objectOrNull("now") {
            SettingsValues(
                text("name"), text("topic"), text("announcement"), text("description"), bool("private"), bool("readOnly"),
                bool("reactWhenReadOnly"), bool("hideSystemMessages"),
            )
        }
        val error = RuleEnds.errors(case).single()
        val f = form(before, again = { now?.let(::record) ?: throw FfiException.NotSignedIn() }, save = { error?.let { e -> throw e } })
        f.change(case.some("typed"))
        f.save()
        f.confirm(true)
        val s = f.state.value
        assertEquals("the save has ended", false, s.busy)
        listOf(case.values("shows"), case.some("sends"), case.bool("partly"), case.bool("closes")) to
            listOf(s.values, sent(SettingsRules.changes(s.edits)), s.partlySaved, s.saved)
    }
}
