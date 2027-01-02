package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.AccountDeletion
import io.github.sokolcloud.rustket.ffi.CredentialFactor
import io.github.sokolcloud.rustket.ffi.CredentialRights
import io.github.sokolcloud.rustket.ffi.DeletionConfirm
import io.github.sokolcloud.rustket.ffi.DeletionOutcome
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.FieldError
import io.github.sokolcloud.rustket.ffi.FieldState
import io.github.sokolcloud.rustket.ffi.FileToSend
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.OwnEmail
import io.github.sokolcloud.rustket.ffi.OwnProfile
import io.github.sokolcloud.rustket.ffi.PasswordCheck
import io.github.sokolcloud.rustket.ffi.PasswordPolicy
import io.github.sokolcloud.rustket.ffi.PasswordRule
import io.github.sokolcloud.rustket.ffi.ProfileCheck
import io.github.sokolcloud.rustket.ffi.ProfileEdits
import io.github.sokolcloud.rustket.ffi.ProfileField
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.SignedOutReason
import java.io.File
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * The own profile, password, e-mail address and the account's deletion against
 * `mobile/rules/own-account.json`, the table they share with the iPhone app (docs/mobile.md,
 * "Rule tables"). Where a model decides, the model itself is asked, on a dispatcher that runs
 * everything at once: no test waits. The words typed in the cases are invented.
 */
class OwnAccountTableTest {
    private val table by lazy(::read)

    private fun read() = RuleTable(
        "own-account.json", "field", "allLocked", "fieldError", "fit", "save", "leave", "picture", "writes", "profileEnd", "readFailure",
        "rule", "rules", "passwordError", "address", "entry", "factor", "proof", "offered", "change", "held", "changeEnd", "codeError",
        "background", "confirm", "deleteSends", "deleteTap", "deleteHeld", "anyway", "deleteEnd", "rooms", "deleteSheet", "doubt", "signedOut",
    )

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)

    @After
    fun stop() = scope.cancel()

    private fun source(path: String): String {
        val rel = "src/main/kotlin/io/github/sokolcloud/rustket/$path"
        val file = listOf(File(rel), File("app/$rel")).firstOrNull { it.isFile } ?: error("$rel not found")
        return SourceGuard.stripComments(file.readText())
    }

    private inline fun <reified E : Enum<E>> JsonMembers.entryOf(name: String): E = RuleTable.entry(text(name))

    private inline fun <reified E : Enum<E>> JsonMembers.entryOrNull(name: String): E? = textOrNull(name)?.let { RuleTable.entry<E>(it) }

    private fun number(json: Json): UInt = ((json as? Json.Number)?.text?.toUIntOrNull()) ?: RuleTable.unknown("number", json)

    // The profile

    private fun model(profile: () -> OwnProfile, check: (ProfileEdits) -> ProfileCheck, save: suspend (ProfileEdits) -> OwnProfile = { profile() }) =
        ProfileModel(
            object : ProfileCalls {
                override suspend fun profile(): OwnProfile = profile()

                override fun check(edits: ProfileEdits): ProfileCheck = check(edits)

                override suspend fun save(edits: ProfileEdits): OwnProfile = save(edits)

                override suspend fun setAvatar(file: FileToSend) = Unit

                override suspend fun resetAvatar() = Unit
            },
            scope, scope, stage = { _, _ -> error("not asked") }, dropCopy = {}, post = {}, log = {},
        ).also { it.open() }

    private val clean = ProfileCheck(null, null, null, true)

    /** Only the composable knows the line under a field that takes no text: it is read from its source. */
    private fun under(state: FieldState): String? {
        val from = source("ui/ProfileScreen.kt").substringAfter("private fun FieldPart(").substringAfter("FieldState.${state.name} ->")
        return when (state) {
            FieldState.EDITABLE -> null
            else -> Regex("""^ \{\s+val (\w+) = str\(R\.string\.(\w+)\)[\s\S]*?supportingText = \{ Text\(\1\) }""").find(from)!!.groupValues[2]
        }
    }

    @Test
    fun whatAFieldShowsAndTakes() {
        val seen = HashSet<Pair<ProfileInput, FieldState>>()
        table.run("field") { case ->
            val input = case.entryOf<ProfileInput>("field")
            val field = ProfileField(case.text("value"), case.entryOf("state"), case.longOrNull("limit")?.toUInt())
            seen += input to field.state
            val profile = ownProfile().let {
                when (input) {
                    ProfileInput.NAME -> it.copy(name = field)
                    ProfileInput.NICKNAME -> it.copy(nickname = field)
                    ProfileInput.BIO -> it.copy(bio = field)
                }
            }
            val m = model({ profile }, { clean })
            case.textOrNull("typed")?.let { m.type(input, it) }
            val key = case.textOrNull("under")
            listOf(case.text("shows"), case.long("max"), case.bool("counter"), key?.replace('.', '_')) to listOf(
                ProfileRules.shown(m.state.value.form, profile, input), ProfileRules.max(field).toLong(),
                field.state == FieldState.EDITABLE && ProfileRules.counted(field), under(field.state),
            )
        }
        assertEquals("every field in every state", ProfileInput.entries.flatMap { i -> FieldState.entries.map { i to it } }.toSet(), seen)
    }

    @Test
    fun allFieldsLocked() = table.run("allLocked") { case ->
        assertTrue("if (ProfileRules.allLocked(profile)) Quiet(str(R.string.account_profile_locked))" in source("ui/ProfileScreen.kt"))
        val p = case.objectOf("states") { ownProfile(nameState = entryOf("name"), nicknameState = entryOf("nickname"), bioState = entryOf("bio")) }
        case.textOrNull("says") to "account.profile_locked".takeIf { ProfileRules.allLocked(p) }
    }

    private fun fieldError(json: Json): FieldError? = when (json) {
        is Json.Null -> null
        is Json.Text -> when (json.value) {
            "required" -> FieldError.Required
            "nameChars" -> FieldError.NameChars
            "locked" -> FieldError.Locked
            else -> RuleTable.unknown("field error", json.value)
        }
        else -> RuleTable.tagged(json, "field error").let { (what, n) -> if (what == "tooLong") FieldError.TooLong(number(n)) else RuleTable.unknown("field error", what) }
    }

    @Test
    fun whatIsWrongWithAField() {
        val held = HashSet<Class<*>>()
        table.run("fieldError") { case ->
            val e = fieldError(case.value("error"))!!.also { held += it.javaClass }
            case.value("says") to RuleEnds.written(ProfileRules.errorKey(e))
        }
        assertEquals("every error", FieldError::class.java.declaredClasses.filter { FieldError::class.java.isAssignableFrom(it) }.toSet(), held)
    }

    @Test
    fun whatAFieldTakesAtItsLimit() = table.run("fit") { case ->
        case.text("text") to ProfileRules.fit(case.text("old"), case.text("new"), case.long("max").toInt())
    }

    private val inputs = ProfileInput.entries.map { RuleTable.word(it.name) }

    private fun JsonMembers.some(name: String): Map<String, String> = RuleEnds.some(value(name), name, inputs) { _, v -> RuleEnds.text(v) }

    private fun JsonMembers.stored(): OwnProfile = objectOf("stored") { ownProfile(text("name"), text("nickname"), text("bio")) }

    private fun sent(e: ProfileEdits): Map<String, String> =
        listOf("name" to e.name, "nickname" to e.nickname, "bio" to e.bio).mapNotNull { (k, v) -> v?.let { k to it } }.toMap()

    @Test
    fun whetherSaveTakesATap() = table.run("save") { case ->
        val stored = case.stored().copy(canSend = case.bool("canSend"))
        val typed = case.some("typed")
        val form = ProfileForm(typed["name"], typed["nickname"], typed["bio"])
        val check = case.objectOrNull("check") { ProfileCheck(fieldError(value("name")), fieldError(value("nickname")), fieldError(value("bio")), bool("changes")) }
        val s = ProfileState(
            open = true, profile = stored, form = form, check = check, busy = case.entryOrNull<ProfileWrite>("busy"), connected = case.bool("connected"),
        )
        val m = model({ stored }, { clean })
        (case.some("sends") to case.bool("takesTap")) to
            (sent(ProfileRules.edits(form, stored)) to (m.takesATap(s) && ProfileRules.canSave(s.check, sending = s.busy != null)))
    }

    @Test
    fun leavingTheProfile() = table.run("leave") { case ->
        val stored = case.stored()
        val never = CompletableDeferred<OwnProfile>()
        val m = model({ stored }, { clean }, save = { never.await() })
        for ((field, text) in case.some("typed")) m.type(RuleTable.entry(field), text)
        if (case.bool("saving")) {
            m.save()
            assertEquals(ProfileWrite.SAVE, m.state.value.busy)
        }
        case.bool("asks") to m.holdLeave()
    }

    @Test
    fun whetherAPictureIsTaken() = table.run("picture") { case ->
        val profile = case.objectOrNull("profile") { ownProfile(avatarChange = bool("change"), canSend = bool("canSend")) }
        val s = ProfileState(open = true, profile = profile, connected = case.bool("connected"), busy = case.entryOrNull<ProfileWrite>("busy"))
        val m = model({ ownProfile() }, { clean })
        case.value("says") to RuleEnds.written(ProfileRules.pickRefused(s, m.takesATap(s)))
    }

    private val address = "someone@example.com"

    @Test
    fun whatEachWriteSays() {
        val held = ArrayList<ProfileWrite>()
        table.run("writes") { case ->
            val w = case.entryOf<ProfileWrite>("write").also { held += it }
            val done = when (w) {
                ProfileWrite.SAVE, ProfileWrite.AVATAR, ProfileWrite.RESET -> ProfileRules.done(w).text
                ProfileWrite.PASSWORD -> CredentialRules.done(CredentialKind.PASSWORD, address)
                ProfileWrite.EMAIL -> CredentialRules.done(CredentialKind.EMAIL, address)
                ProfileWrite.KEYS -> CredentialRules.done(CredentialKind.ENCRYPTION_RESET, address)
                ProfileWrite.DELETE -> DeleteRules.signedOutLine(deleted = true, running = false, unsure = false, reason = null, keysReset = false)
            }
            (case.value("running") to case.value("done")) to (RuleEnds.written(CredentialRules.busyText(w)) to RuleEnds.written(done))
        }
        assertEquals("every write once", ProfileWrite.entries.toList(), held.sorted())
    }

    private fun profileEnd(w: ProfileWrite, e: FfiException) = ProfileRules.errorText(w, e).run {
        Triple(RuleEnds.written(text), unsure, RuleEnds.written(ProfileRules.notice(this)))
    }

    @Test
    fun whatTheEndOfAProfileWriteSays() {
        table.run("profileEnd") { case ->
            val writes = RuleEnds.texts(case, "writes").map { RuleTable.entry<ProfileWrite>(it) }
            val ends = RuleEnds.errors(case)
            val given = writes.map { w -> RuleEnds.same(ends) { profileEnd(w, it!!) } }.distinct()
            listOf(Triple(case.value("says"), case.bool("unsure"), case.value("later"))) to given
        }
        for (w in listOf(ProfileWrite.SAVE, ProfileWrite.AVATAR, ProfileWrite.RESET)) {
            RuleEnds.assertEvery(read(), "profileEnd", of = { RuleTable.word(w.name) in RuleEnds.texts(it, "writes") }) { profileEnd(w, it) }
        }
    }

    @Test
    fun whyTheProfileCannotBeRead() {
        fun end(e: FfiException) = RuleEnds.written(ProfileRules.readFailure(e))
        table.run("readFailure") { case -> RuleEnds.errors(case).let { ends -> case.value("says") to RuleEnds.same(ends) { end(it!!) } } }
        RuleEnds.assertEvery(read(), "readFailure", end = ::end)
    }

    // The password and the e-mail address

    private fun rule(json: Json): PasswordRule {
        if (json is Json.Text) {
            return when (json.value) {
                "lowercase" -> PasswordRule.Lowercase
                "uppercase" -> PasswordRule.Uppercase
                "number" -> PasswordRule.Number
                "special" -> PasswordRule.Special
                else -> RuleTable.unknown("rule", json.value)
            }
        }
        val (what, n) = RuleTable.tagged(json, "rule")
        return when (what) {
            "minLength" -> PasswordRule.MinLength(number(n))
            "maxLength" -> PasswordRule.MaxLength(number(n))
            "maxRepeating" -> PasswordRule.MaxRepeating(number(n))
            else -> RuleTable.unknown("rule", what)
        }
    }

    @Test
    fun theSentenceOfARule() {
        val held = HashSet<Class<*>>()
        table.run("rule") { case ->
            val r = rule(case.value("rule")).also { held += it.javaClass }
            case.value("says") to RuleEnds.written(CredentialRules.ruleText(r))
        }
        assertEquals("every rule", PasswordRule::class.java.declaredClasses.filter { PasswordRule::class.java.isAssignableFrom(it) }.toSet(), held)
    }

    @Test
    fun theRulesUnderThePassword() = table.run("rules") { case ->
        val policy = when (val p = case.value("policy")) {
            is Json.Array -> PasswordPolicy(p.items.map(::rule))
            is Json.Null -> null
            else -> RuleTable.unknown("policy", p)
        }
        val check = passwordCheck(known = case.bool("known"), unmet = case.list("unmet").map(::rule))
        val wanted = when (val s = case.value("met")) {
            is Json.Array -> s.items.map { (it as? Json.Bool ?: RuleTable.unknown("met", it)).value }
            is Json.Null -> null
            else -> RuleTable.unknown("met", s)
        }
        val lines = CredentialRules.rules(policy, check)
        assertEquals("in the policy's order", policy?.rules.takeIf { lines != null }, lines?.map { it.rule })
        wanted to lines?.map { it.met }
    }

    private val fields = CredentialField.entries.map { RuleTable.word(it.name) }

    private fun JsonMembers.form(name: String): Map<String, String> = RuleEnds.some(value(name), name, fields) { _, v -> RuleEnds.text(v) }

    private fun form(of: Map<String, String>) =
        CredentialForm(of["newPassword"].orEmpty(), of["confirm"].orEmpty(), of["address"].orEmpty(), of["proof"].orEmpty())

    private fun JsonMembers.check(): PasswordCheck? = objectOrNull("check") {
        PasswordCheck(bool("known"), list("unmet").map(::rule), bool("mismatch"), bool("empty"), bool("tooLong"))
    }

    @Test
    fun whatIsWrongWithANewPassword() = table.run("passwordError") { case ->
        val typed = RuleEnds.texts(case, "typed").map { RuleTable.entry<CredentialField>(it) }.toSet()
        val s = CredentialState(
            kind = CredentialKind.PASSWORD, check = case.check(), typed = typed,
            form = CredentialForm(confirm = if (case.bool("confirmFilled")) "willow" else ""),
        )
        (case.value("newPassword") to case.value("confirm")) to
            (RuleEnds.written(CredentialRules.error(s, CredentialField.NEW_PASSWORD)) to RuleEnds.written(CredentialRules.error(s, CredentialField.CONFIRM)))
    }

    private fun sheet(kind: CredentialKind, factor: CredentialFactor?, own: String? = null, rights: FieldState = FieldState.EDITABLE) = CredentialState(
        kind = kind, factor = factor,
        profile = ownProfile().copy(
            email = own?.let { OwnEmail(it, true) }, credentials = CredentialRights(rights, rights, factor ?: CredentialFactor.NONE),
        ),
    )

    @Test
    fun whetherAnAddressIsNew() = table.run("address") { case ->
        val s = sheet(CredentialKind.EMAIL, CredentialFactor.NONE, case.textOrNull("own")).copy(form = CredentialForm(address = case.text("typed")))
        (case.value("says") to case.bool("takesTap")) to
            (RuleEnds.written(CredentialRules.error(s, CredentialField.ADDRESS)) to CredentialRules.canSubmit(s, takes = true))
    }

    @Test
    fun whatAFieldOfTheSheetIs() {
        val seen = HashSet<InputKind>()
        table.run("entry") { case ->
            val kind = CredentialRules.input(case.entryOf("field"), case.entryOf<CredentialFactor>("factor")).also { seen += it }
            (case.bool("secret") to case.longOrNull("max")) to (CredentialRules.secure(kind) to CredentialRules.maxLength(kind)?.toLong())
        }
        assertEquals("every kind of field", InputKind.entries.toSet(), seen)
    }

    @Test
    fun whatTheSecondFactorAsks() {
        val seen = HashSet<Pair<CredentialFactor, CodeStep>>()
        table.run("factor") { case ->
            val f = case.entryOf<CredentialFactor>("factor")
            val code = case.entryOf<CodeStep>("code")
            seen += f to code
            val field = CredentialRules.showsProof(f, code)
            listOf(case.value("help"), case.value("button"), case.value("field"), case.bool("first")) to listOf(
                RuleEnds.written(CredentialRules.proofHelp(f, code, case.textOrNull("username"))),
                RuleEnds.written(if (CredentialRules.asksForCode(f)) CredentialRules.codeButton(code) else null),
                RuleEnds.written(if (field) CredentialRules.proofLabel(f) else null),
                CredentialRules.codeFirst(CredentialKind.PASSWORD, f),
            )
        }
        val email = CodeStep.entries.map { CredentialFactor.EMAIL to it }
        assertEquals("every factor", CredentialFactor.entries.map { it to CodeStep.NOT_SENT }.toSet() + email, seen)
    }

    @Test
    fun whatGoesOutAsTheProof() = table.run("proof") { case ->
        case.textOrNull("sends") to CredentialRules.proof(case.entryOf("factor"), case.text("typed"))
    }

    @Test
    fun whetherAChangeIsOffered() = table.run("offered") { case ->
        val kind = case.entryOf<CredentialKind>("change")
        val p = ownProfile(deletion = AccountDeletion(true, case.entryOf("confirm"))).let {
            val state = case.entryOf<FieldState>("state")
            it.copy(credentials = CredentialRights(state, state, CredentialFactor.NONE))
        }
        val offered = CredentialRules.offered(p, kind)
        (case.bool("button") to case.value("says")) to (offered to RuleEnds.written(if (offered) null else CredentialRules.lockedText(p, kind)))
    }

    @Test
    fun whetherTheChangeTakesATap() = table.run("change") { case ->
        val s = sheet(case.entryOf("change"), case.entryOrNull<CredentialFactor>("factor"), own = "old@example.com", rights = case.entryOf("state")).copy(
            form = form(case.form("typed")), check = case.check(), code = case.entryOf("code"), loading = case.bool("loading"), sending = case.bool("sending"),
            readFailure = if (case.bool("unread")) text("errors.network") else null,
        )
        case.bool("takesTap") to CredentialRules.canSubmit(s, takes = case.bool("slotFree"))
    }

    /** The profile screen's state of a case: what every sheet over it waits for. */
    private fun JsonMembers.screen(allowed: Boolean = true): ProfileState = objectOf("screen") {
        ProfileState(
            open = true,
            profile = textOrNull("profile")?.let { word ->
                val canSend = when (word) {
                    "sends" -> true
                    "cannotSend" -> false
                    else -> RuleTable.unknown("profile", word)
                }
                ownProfile(canSend = canSend, deletion = AccountDeletion(allowed, DeletionConfirm.PASSWORD))
            },
            loading = bool("loading"), readFailure = failure("failed"), connected = bool("connected"), busy = entryOrNull<ProfileWrite>("busy"),
        )
    }

    /** What reading the profile answered, as `readFailure` says it; null: it did not fail. */
    private fun JsonMembers.failure(name: String): LocalizedText? =
        value(name).takeIf { it !is Json.Null }?.let { ProfileRules.readFailure(RuleEnds.error(it)) }

    @Test
    fun whyTheChangeRests() = table.run("held") { case ->
        val s = sheet(CredentialKind.PASSWORD, CredentialFactor.NONE).copy(readFailure = case.failure("failed"), sending = case.bool("sending"))
        val screen = case.screen()
        (case.value("says") to case.bool("retry")) to (RuleEnds.written(CredentialRules.heldBack(s, screen)) to CredentialRules.retries(s, screen))
    }

    private fun changeEnd(kind: CredentialKind, factor: CredentialFactor, e: FfiException, long: Boolean) =
        CredentialRules.outcome(kind, factor, e, long).let { o ->
            listOf(
                o.field?.let { RuleTable.word(it.name) }, RuleEnds.written(o.text), RuleEnds.written(CredentialRules.maybeLine(kind, o)), o.unsure, o.clearProof,
                o.newCode, o.reread, o.policyAgain, RuleEnds.written(CredentialRules.notice(kind, o)),
            )
        }

    @Test
    fun whatTheEndOfAChangeSays() {
        val factors = CredentialFactor.entries
        table.run("changeEnd") { case ->
            val kind = case.entryOf<CredentialKind>("change")
            val of = RuleEnds.texts(case, "factors").map { RuleTable.entry<CredentialFactor>(it) }.ifEmpty { factors }
            val long = case.bool("proofTooLong")
            val ends = RuleEnds.errors(case)
            val given = of.map { f -> RuleEnds.same(ends) { changeEnd(kind, f, it!!, long) } }.distinct()
            listOf(
                listOf(
                    case.textOrNull("at"), case.value("says"), case.value("maybe"), case.bool("unsure"), case.bool("clearsProof"), case.bool("newCode"),
                    case.bool("readsProfile"), case.bool("readsPolicy"), case.value("later"),
                ),
            ) to given
        }
        for (kind in CredentialKind.entries) {
            // The address has a sentence of its own for `other`: another refusal stands for the usual ones.
            val usual = if (kind == CredentialKind.EMAIL) Refusal.NOT_SENT else Refusal.OTHER
            RuleEnds.assertEvery(read(), "changeEnd", usual, { it.entryOf<CredentialKind>("change") == kind }) { changeEnd(kind, CredentialFactor.TOTP, it, false) }
        }
    }

    @Test
    fun whyNoCodeWasSent() {
        fun end(e: FfiException) = RuleEnds.written(CredentialRules.codeError(e))
        table.run("codeError") { case -> RuleEnds.errors(case).let { ends -> case.value("says") to RuleEnds.same(ends) { end(it!!) } } }
        RuleEnds.assertEvery(read(), "codeError", end = ::end)
    }

    @Test
    fun whatTheBackgroundEmpties() = table.run("background") { case ->
        val profile = ownProfile().copy(credentials = CredentialRights(FieldState.EDITABLE, FieldState.EDITABLE, CredentialFactor.PASSWORD))
        val m = CredentialModel(
            object : CredentialCalls {
                override suspend fun profile(): OwnProfile = profile

                override suspend fun passwordPolicy(): PasswordPolicy = PasswordPolicy(emptyList())

                override fun checkPassword(new: String, confirm: String): PasswordCheck = passwordCheck()

                override suspend fun requestProfileCode() = Unit

                override suspend fun changePassword(newPassword: String, factor: CredentialFactor, proof: String?): OwnProfile = profile

                override suspend fun changeEmail(address: String, factor: CredentialFactor, proof: String?): OwnProfile = profile

                override suspend fun resetKeys(factor: CredentialFactor, proof: String?) = Unit
            },
            model({ profile }, { clean }), scope, scope, post = {}, log = {},
        )
        m.open(case.entryOf("change"))
        for ((field, text) in case.form("typed")) assertTrue(field, m.type(RuleTable.entry(field), text))
        m.background()
        val s = m.state.value
        val left = CredentialField.entries.filter { s.form.of(it).isNotEmpty() }.associate { RuleTable.word(it.name) to s.form.of(it) }
        (case.form("left") to case.bool("saysSo")) to (left to s.cleared)
    }

    // Deleting the account

    @Test
    fun whatConfirmsADeletion() {
        val held = table.cases("confirm").map { case ->
            val confirm = case.members.entryOf<DeletionConfirm>("confirm")
            assertEquals(case.name, case.members.value("label"), RuleEnds.written(DeleteRules.fieldLabel(confirm)))
            assertEquals(case.name, case.members.bool("secret"), DeleteRules.secure(confirm))
            assertEquals(case.name, case.members.long("max"), DeleteRules.fit("", "x".repeat(5_000)).length.toLong())
            case.members.end()
            confirm
        }
        assertEquals(DeletionConfirm.entries.toList(), held)
    }

    @Test
    fun whatGoesOutWithADeletion() = table.run("deleteSends") { case ->
        case.text("sends") to DeleteRules.confirmation(case.entryOf("confirm"), case.text("typed"), case.textOrNull("own"))
    }

    @Test
    fun whetherTheDeletionTakesATap() = table.run("deleteTap") { case ->
        val s = DeletionState(open = true, secret = case.text("typed"), sending = case.bool("sending"), owner = if (case.bool("warned")) OwnerRooms() else null)
        case.bool("takesTap") to DeleteRules.canSubmit(s, takes = case.bool("slotFree"))
    }

    @Test
    fun whyTheDeletionRests() = table.run("deleteHeld") { case ->
        val s = DeletionState(open = true, secret = "willow", sending = case.bool("sending"))
        val screen = case.screen(allowed = case.bool("allowed"))
        (case.value("says") to case.bool("onlyRefused")) to (RuleEnds.written(DeleteRules.heldBack(s, screen)) to DeleteRules.switchedOff(s, screen))
    }

    @Test
    fun whenDeleteAnywayTakesATap() = table.run("anyway") { case ->
        val gate = ConfirmGate()
        case.objects("steps") {
            val at = long("atMs")
            when (val what = text("what")) {
                "shown" -> gate.shown(1u, at)
                "hidden" -> gate.hidden()
                "touched" -> gate.touched(at)
                "tap" -> Unit
                else -> RuleTable.unknown("what", what)
            }
            bool("takesTap") to gate.acceptEnabled(1u, at)
        }.unzip()
    }

    private fun deleteEnd(confirm: DeletionConfirm, e: FfiException): List<Any?> = when (val end = DeleteRules.end(confirm, e)) {
        is DeleteEnd.Failed -> listOf(
            if (end.unsure) "unknown" else "notDeleted", RuleEnds.written(end.text), end.atField, end.clear, end.reread, RuleEnds.written(DeleteRules.notice(end)),
        )
        DeleteEnd.Stopped -> listOf("closes", Json.Null, false, false, false, RuleEnds.written(DeleteRules.notice(end)))
        else -> RuleTable.unknown("end", end)
    }

    @Test
    fun whatTheEndOfADeletionSays() {
        table.run("deleteEnd") { case ->
            val confirms = RuleEnds.texts(case, "confirms").map { RuleTable.entry<DeletionConfirm>(it) }
            val ends = RuleEnds.errors(case)
            val given = confirms.map { c -> RuleEnds.same(ends) { deleteEnd(c, it!!) } }.distinct()
            listOf(
                listOf(case.text("end"), case.value("says"), case.bool("atField"), case.bool("empties"), case.bool("readsProfile"), case.value("later")),
            ) to given
        }
        for (c in DeletionConfirm.entries) {
            RuleEnds.assertEvery(read(), "deleteEnd", of = { RuleTable.word(c.name) in RuleEnds.texts(it, "confirms") }) { deleteEnd(c, it) }
        }
    }

    private fun JsonMembers.rooms() = DeletionOutcome.LastOwner(
        RuleEnds.texts(this, "newOwner"), long("moreNewOwner").toUInt(), RuleEnds.texts(this, "removed"), long("moreRemoved").toUInt(),
    )

    @Test
    fun whatTheLastOwnerReads() = table.run("rooms") { case ->
        val end = DeleteRules.end(case.rooms()) as DeleteEnd.LastOwner
        assertEquals(text("legal.delete_failed", "error" to text("legal.delete_last_owner")), DeleteRules.notice(end))
        case.list("lines") to DeleteRules.ownerLines(end.rooms).map(RuleEnds::written)
    }

    private data class Sheet(val open: Boolean, val confirm: String?, val text: String, val warning: Boolean, val error: Json, val said: Json, val cleared: Boolean)

    private data class Sent(val secret: String, val relinquish: Boolean)

    @Test
    fun theDeletionsSheetStepByStep() = table.run("deleteSheet") { case ->
        var confirm = case.entryOf<DeletionConfirm>("confirm")
        fun own() = ownProfile(deletion = AccountDeletion(true, confirm))
        val p = model(::own, { clean })
        var sent: Sent? = null
        var answer = CompletableDeferred<DeletionOutcome>()
        val m = DeleteModel(
            { secret, relinquish ->
                sent = Sent(secret, relinquish)
                answer.await()
            },
            p, scope, post = {}, log = {}, deleted = {}, ended = { false },
        )
        m.open(confirm)
        val follows = scope.launch { m.followProfile() }
        val steps = case.objects("steps") {
            sent = null
            val step = value("step")
            if (step is Json.Text) {
                when (step.value) {
                    "delete" -> m.submit(relinquish = false)
                    "deleteAnyway" -> m.submit(relinquish = true)
                    "cancel" -> m.cancel()
                    "background" -> m.background()
                    else -> RuleTable.unknown("step", step.value)
                }
            } else {
                val (what, of) = RuleTable.tagged(step, "step")
                when {
                    what == "type" && of is Json.Text -> m.type(of.value)
                    what == "confirm" && of is Json.Text -> {
                        confirm = RuleTable.entry(of.value)
                        p.stateChanged()
                    }
                    what == "answers" -> {
                        val a = answer.also { answer = CompletableDeferred() }
                        if (of == Json.Text("deleted")) {
                            a.complete(DeletionOutcome.Deleted)
                        } else if (of == Json.Text("lastOwner")) {
                            a.complete(DeletionOutcome.LastOwner(listOf("garden"), 0u, emptyList(), 0u))
                        } else {
                            a.completeExceptionally(RuleEnds.error(of))
                        }
                    }
                    else -> RuleTable.unknown("step", step)
                }
            }
            val sends = objectOrNull("sends") { Sent(text("text"), bool("anyway")) }
            val sheet = objectOrNull("sheet") {
                Sheet(true, text("confirm"), text("text"), bool("warning"), value("error"), value("says"), bool("cleared"))
            } ?: Sheet(false, null, "", false, Json.Null, Json.Null, false)
            val s = m.state.value
            val given = Sheet(
                s.open, RuleTable.word(s.confirm.name).takeIf { s.open }, s.secret, s.owner != null, RuleEnds.written(s.error), RuleEnds.written(s.said), s.cleared,
            )
            (sends to sheet) to (sent to given)
        }
        follows.cancel()
        steps.map { it.first } to steps.map { it.second }
    }

    @Test
    fun whetherTheAccountMayBeGone() = table.run("doubt") { case ->
        val end = when (val json = case.value("end")) {
            Json.Text("deleted") -> DeleteEnd.Deleted
            Json.Text("lastOwner") -> DeleteEnd.LastOwner(OwnerRooms())
            else -> DeleteRules.end(DeletionConfirm.PASSWORD, RuleEnds.error(json))
        }
        case.bool("after") to DeleteRules.unsure(case.bool("before"), end)
    }

    @Test
    fun whatTheLoginScreenSays() = table.run("signedOut") { case ->
        case.value("says") to RuleEnds.written(
            DeleteRules.signedOutLine(
                case.bool("deleted"), case.bool("running"), case.bool("unsure"), case.entryOrNull<SignedOutReason>("reason"), case.bool("keysReset"),
            ),
        )
    }
}
