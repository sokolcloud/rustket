package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.BlockAction
import io.github.sokolcloud.rustket.ffi.BlockIgnore
import io.github.sokolcloud.rustket.ffi.BlockOutcome
import io.github.sokolcloud.rustket.ffi.Blocking
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.MemberAction
import io.github.sokolcloud.rustket.ffi.MemberActions
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.TextValue
import io.github.sokolcloud.rustket.ffi.UserCard
import io.github.sokolcloud.rustket.ffi.UserRef
import java.io.File
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * A person's card, its actions, a block and a report against `mobile/rules/people.json`, the
 * table they share with the iPhone app (docs/mobile.md, "Rule tables").
 */
class PeopleTableTest {
    private val table by lazy(::read)

    private fun read() = RuleTable(
        "people.json", "rows", "roles", "time", "message", "actions", "offered", "question", "memberEnd", "blockEnd", "reportEnd",
        "fit", "left", "sendable",
    )

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)

    @After
    fun stop() = scope.cancel()

    /** The object [name] read by [read] to its end; null for `null`. */
    private fun <T> JsonMembers.objectOrNull(name: String, read: JsonMembers.() -> T): T? {
        val json = value(name)
        return if (json is Json.Null) null else JsonMembers(json, name).run { read().also { end() } }
    }

    private fun JsonMembers.texts(name: String): List<String> =
        list(name).map { (it as? Json.Text ?: RuleTable.unknown(name, it)).value }

    private fun JsonMembers.textsOrNull(name: String): List<String>? = value(name).let { json ->
        when (json) {
            is Json.Null -> null
            is Json.Array -> json.items.map { (it as? Json.Text ?: RuleTable.unknown(name, it)).value }
            else -> RuleTable.unknown(name, json)
        }
    }

    // The card

    /** What the composable draws for each word, in the order of its source. */
    private val drawn = listOf(
        "avatar" to "Avatar(serverId,",
        "name" to "card.name.ifEmpty",
        "username" to "if (card.username.isNotEmpty())",
        "status" to "listOfNotNull(presence, card.statusText)",
        "roles" to "if (roles.isNotEmpty())",
        "time" to "card.utcOffsetMin?.let { LocalTime(it) }",
        "bio" to "card.bio?.takeIf { it.isNotBlank() }",
        "message" to "if (CardRules.action(card) != null)",
        "actions" to "for (a in actions)",
        "report" to "if (report)",
    )

    private fun source(path: String): String {
        val rel = "src/main/kotlin/io/github/sokolcloud/rustket/$path"
        val file = listOf(File(rel), File("app/$rel")).firstOrNull { it.isFile } ?: error("$rel not found")
        return SourceGuard.stripComments(file.readText())
    }

    /** Only the composables know the order of the rows: it is read from their source. */
    @Test
    fun theRowsOfTheCard() {
        val person = source("ui/People.kt").substringAfter("private fun Person(").substringBefore("\n}\n")
        assertTrue(person.trimEnd().endsWith("MemberActionRows(core, model, card)"))
        val code = person + source("ui/Admin.kt").substringAfter("internal fun MemberActionRows(").substringBefore("\n}\n")
        val places = drawn.map { (word, part) -> code.indexOf(part).also { assertTrue("$word: $part", it >= 0) } }
        assertEquals("the order in the source", places.sorted(), places)
        table.run("rows") { case ->
            val message = case.bool("message")
            val card = case.objectOrNull("card") {
                userCard(
                    name = text("name"), username = text("username"), statusText = textOrNull("statusText"), roles = texts("roles"),
                    roomRoles = textsOrNull("roomRoles"), utcOffsetMin = longOrNull("offsetMin")?.toInt(), bio = textOrNull("bio"),
                    canMessage = message, canReport = case.bool("report"),
                    member = if (case.bool("actions")) memberActions(remove = true) else null,
                )
            } ?: RuleTable.unknown("card", null)
            val m = model(card, room = true)
            val state = CardState(card, loading = false)
            val given = drawn.map { it.first }.filter { word ->
                when (word) {
                    "username" -> card.username.isNotEmpty()
                    "roles" -> CardRules.roles(card).isNotEmpty()
                    "time" -> CardRules.localTime(0, card.utcOffsetMin) != null
                    "bio" -> !card.bio.isNullOrBlank()
                    "message" -> CardRules.action(card) != null
                    "actions" -> m.actions(state).isNotEmpty()
                    "report" -> m.canReport(state)
                    else -> true
                }
            }
            case.texts("shows").onEach { w -> if (drawn.none { it.first == w }) RuleTable.unknown("row", w) } to given
        }
    }

    @Test
    fun theRoles() = table.run("roles") { case ->
        val card = userCard(roles = case.texts("roles"), roomRoles = case.textsOrNull("roomRoles"))
        val wanted = case.list("shows").map { json -> JsonMembers(json, "role").run { (text("id") to textOrNull("key")).also { end() } } }
        wanted to CardRules.roles(card).map { it.id to it.label?.key }
    }

    @Test
    fun theTimeThere() = table.run("time") { case ->
        case.textOrNull("shows") to CardRules.localTime(RuleTable.moment(case.text("now")), case.longOrNull("offsetMin")?.toInt())
    }

    @Test
    fun whatMessageOpens() = table.run("message") { case ->
        val opens = case.value("opens").takeIf { it !is Json.Null }?.let { json ->
            val (what, to) = RuleTable.tagged(json, "opens")
            val id = (to as? Json.Text ?: RuleTable.unknown(what, to)).value
            when (what) {
                "room" -> CardAction.Room(id)
                "user" -> CardAction.User(id)
                else -> RuleTable.unknown("opens", what)
            }
        }
        opens to CardRules.action(
            userCard(isMe = case.bool("isMe"), canMessage = case.bool("canMessage"), directRid = case.textOrNull("directRid"), username = case.text("username")),
        )
    }

    // What it offers

    private fun model(card: UserCard, room: Boolean) = UserCardModel(
        "srv", UserRef.Id(card.userId), if (room) "R" else null, CoroutineScope(scope.coroutineContext + SupervisorJob()),
        { _, _ -> card }, {},
        act = if (room) ({ _, _, _ -> }) else null,
        blockPerson = { _, _, _ -> error("not asked") },
    ).also { it.close() }

    @Test
    fun theActionsTheirLabelsAndColour() {
        val held = table.cases("actions").map { case ->
            val a = RuleTable.entry<MemberAction>(case.name)
            case.members.run {
                assertEquals(case.name, text("label"), MemberRules.label(a).key)
                assertEquals(case.name, text("inTeam"), MemberRules.label(a, team = true).key)
                assertEquals(case.name, bool("destructive"), MemberRules.destructive(a))
                assertEquals(case.name, text("done"), MemberRules.done(a, "Sam").key)
                end()
            }
            a
        }
        assertEquals("every action", MemberAction.entries.toSet(), held.toSet())
    }

    @Test
    fun whichActionsAreOffered() {
        val seen = HashSet<MemberAction>()
        table.run("offered") { case ->
            val card = userCard(
                member = case.objectOrNull("member") {
                    MemberActions(
                        RuleTable.entry(text("owner")), RuleTable.entry(text("moderator")), RuleTable.entry(text("leader")),
                        RuleTable.entry(text("mute")), bool("remove"), RuleTable.entry(text("ignore")),
                    )
                },
                block = RuleTable.entry(case.text("block")),
                blocking = Blocking(RuleTable.entry(case.text("blocking")), ignores = false),
            )
            val wanted = case.texts("actions").map { RuleTable.entry<MemberAction>(it) }
            seen += wanted
            wanted to model(card, case.bool("room")).actions(CardState(card, loading = false, actionsGone = case.bool("gone")))
        }
        assertEquals("every action", MemberAction.entries.toSet(), seen)
    }

    @Test
    fun whatIsAskedFirst() = table.run("question") { case ->
        val a = RuleTable.entry<MemberAction>(case.text("action"))
        val card = userCard(
            block = if (case.bool("direct")) BlockAction.BLOCK else BlockAction.NOT_OFFERED,
            blocking = Blocking(BlockAction.BLOCK, case.bool("ignores")),
        )
        val asked = model(card, room = true).question(a, card, "Sam", "office")
        assertEquals("$a asks", asked != null, MemberRules.confirms(a))
        val names = asked?.args.orEmpty().any { it.name == "room" }
        (case.textOrNull("asks") to case.textOrNull("noName")) to (asked?.key to if (names) MemberRules.thisRoom(a).key else null)
    }

    // The ends

    private val errors: Map<String, FfiException> = listOf(
        FfiException.Internal("x"), FfiException.InvalidArgument("x"), FfiException.Unsupported("x"), FfiException.NotInitialized("x"),
        FfiException.InvalidUrl("x"), FfiException.Network("x"), FfiException.Timeout(), FfiException.Tls("x"), FfiException.NotRocketChat(),
        FfiException.TwoFactorInvalid(), FfiException.Server("x"), FfiException.NoLoginInProgress(), FfiException.NotSignedIn(),
        FfiException.NotConnected(), FfiException.UnknownServer(), FfiException.UnknownRoom(), FfiException.EncryptionRequired(),
        FfiException.Cancelled(), FfiException.AccountStopped(), FfiException.CleartextNotAllowed("x"),
    ).associateBy { RuleTable.word(it.javaClass.simpleName) }

    private fun error(json: Json): FfiException {
        if (json is Json.Text) return errors[json.value] ?: RuleTable.unknown("error", json.value)
        val (what, of) = RuleTable.tagged(json, "error")
        return when {
            what == "refused" && of is Json.Text -> FfiException.Refused(RuleTable.entry<Refusal>(of.value))
            what == "rateLimited" && of is Json.Null -> FfiException.RateLimited(null)
            what == "rateLimited" && of is Json.Number -> FfiException.RateLimited(of.text.toULongOrNull() ?: RuleTable.unknown(what, of.text))
            else -> RuleTable.unknown("error", json)
        }
    }

    /** The errors of a case: one end for each of them, or for none (null). */
    private fun JsonMembers.ends(name: String): List<FfiException?> = list(name).map(::error).ifEmpty { listOf(null) }

    /** What [end] gives for [ends], which is the same for each of them. */
    private fun <T> same(ends: List<FfiException?>, end: (FfiException?) -> T): T {
        val first = end(ends.first())
        for (e in ends) assertEquals("$e", first, end(e))
        return first
    }

    private fun LocalizedText.nested(name: String): String? = (args.firstOrNull { it.name == name }?.value as? TextValue.Localized)?.value?.key

    /** Each kind whose write may have happened stands in [list], in a case that says so by [key]. */
    private fun assertEveryDoubt(list: String, member: String, key: String) {
        val held = read().cases(list).filter { it.members.text("says") == key }
            .flatMap { c -> if (member == "errors") c.members.ends("errors") else c.members.objectOrNull("outcome") { text("ignore"); ends("failed") }.orEmpty() }
        val doubts = errors.values.filter(WriteRules::mayHaveHappened).map { it.javaClass }.toSet()
        assertEquals("$list: $key", doubts, held.mapNotNull { it?.javaClass }.toSet() intersect doubts)
    }

    @Test
    fun whatTheEndOfAMembersActionSays() {
        table.run("memberEnd") { case ->
            val a = RuleTable.entry<MemberAction>(case.text("action"))
            // The sentence, an error, the card read again, the actions gone, the members read again.
            val wanted = listOf(case.text("says"), case.bool("error"), case.bool("readAgain"), case.bool("actionsGone"), case.bool("membersChanged"))
            wanted to same(case.ends("errors")) { e -> MemberRules.outcome(a, "Sam", e).run { listOf(line.key, failed, readAgain, actionsGone, membersChanged) } }
        }
    }

    @Test
    fun whatTheEndOfABlockSays() {
        table.run("blockEnd") { case ->
            val a = RuleTable.entry<MemberAction>(case.text("action"))
            val calls = case.ends("errors")
            val outcomes = case.objectOrNull("outcome") {
                val ignore = RuleTable.entry<BlockIgnore>(text("ignore"))
                ends("failed").map { BlockOutcome(ignore, it?.let(ErrorText::info)) }
            }
            assertTrue("an outcome or errors, not both", outcomes == null || calls == listOf(null))
            val given = outcomes?.map { MemberRules.blockOutcome(a, "Sam", it, null) } ?: calls.map { MemberRules.blockOutcome(a, "Sam", null, it) }
            val said = given.map { o ->
                assertEquals("the card's room and its members stay", false to false, o.actionsGone to o.membersChanged)
                listOf(o.line.key, o.line.nested("why"), o.shown?.key, o.failed, o.readAgain, o.tell)
            }.distinct()
            listOf(
                listOf(case.text("says"), case.textOrNull("why"), case.textOrNull("shown"), case.bool("error"), case.bool("readAgain"), case.bool("tell")),
            ) to said
        }
    }

    @Test
    fun whatTheEndOfAReportSays() {
        val room = OpenRoom("srv", "R")
        table.run("reportEnd") { case ->
            val about = when (val word = case.text("about")) {
                "message" -> ReportTarget.Message(room, null, "m1")
                "author" -> ReportTarget.Author(room, null, "m1", "sam")
                "user" -> ReportTarget.User("u-sam", "sam")
                else -> RuleTable.unknown("about", word)
            }
            val sendable = case.bool("sendable")
            // The sentence with its two parts, whether the sheet closes, the doubt, the notice over a closed sheet.
            val wanted = listOf(case.text("says"), case.textOrNull("failed"), case.textOrNull("why"), case.bool("closes"), case.bool("unsure"), case.text("later"))
            wanted to same(case.ends("errors")) { e ->
                when (val end = ReportRules.end(about, e, sendable)) {
                    is ReportEnd.Sent -> listOf(end.notice.key, null, null, true, false, end.notice.key)
                    is ReportEnd.Kept -> end.said.run { listOf(text.key, text.nested("failed"), text.nested("why"), false, unsure, ReportRules.notice(end, e).key) }
                }
            }
        }
    }

    /** No kind of error whose write may have happened is missing in the three lists. */
    @Test
    fun everyDoubtStandsInTheTable() {
        assertEveryDoubt("memberEnd", "errors", "mobile.member.may_have_happened")
        assertEveryDoubt("reportEnd", "errors", "mobile.report.maybe_sent")
        assertEveryDoubt("blockEnd", "errors", "mobile.block.unknown")
        assertEveryDoubt("blockEnd", "outcome", "mobile.block.half_unknown")
    }

    // The report's field

    @Test
    fun whatTheFieldTakes() = table.run("fit") { case ->
        val (text, cursor) = ReportRules.fitted(case.text("old"), case.text("new"), case.long("max").toInt())
        (case.text("text") to case.textOrNull("cursor")) to (text to cursor?.let { text.substring(0, it) })
    }

    @Test
    fun whatIsLeft() = table.run("left") { case ->
        case.longOrNull("left") to ReportRules.left(case.text("text").repeat(case.long("times").toInt()), case.long("max").toInt())?.toLong()
    }

    @Test
    fun whatMayBeSent() = table.run("sendable") { case ->
        case.bool("takes") to ReportRules.sendable(case.text("text"), case.long("max").toInt())
    }
}
