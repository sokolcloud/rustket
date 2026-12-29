package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.MessageAction
import io.github.sokolcloud.rustket.ffi.ReactionStub
import org.junit.Assert.assertEquals
import org.junit.Test

/**
 * The menu of a message, its quick reactions and the picker against
 * `mobile/rules/message-actions.json`, the table they share with the iPhone app (docs/mobile.md, "Rule tables").
 */
class MessageActionsTableTest {
    private val table by lazy { RuleTable("message-actions.json", "quick", "picker", "given", "tap", "menu", "entries") }

    /** `REPLY_THREAD` as the table writes it: `replyThread`. */
    private fun word(name: String): String =
        name.split('_').joinToString("") { it.lowercase().replaceFirstChar(Char::uppercase) }.replaceFirstChar(Char::lowercase)

    private val actions = MessageAction.entries.associateBy { word(it.name) }
    private val items = MenuItem.entries.associateBy { word(it.name) }

    private fun action(word: String): MessageAction = actions[word] ?: RuleTable.unknown("action", word)

    private fun item(word: String): MenuItem = items[word] ?: RuleTable.unknown("entry", word)

    private fun JsonMembers.texts(name: String): List<String> =
        list(name).map { (it as? Json.Text ?: RuleTable.unknown(name, it)).value }

    private fun JsonMembers.reactions(): List<ReactionStub> = list("reactions").map { json ->
        JsonMembers(json, "reaction").run {
            val image = if (bool("custom")) "https://chat.example.com/emoji-custom/a.png" else null
            ReactionStub(text("key"), text("emoji"), image, 1u, bool("mine")).also { end() }
        }
    }

    @Test
    fun theQuickRowsEmoji() {
        val wanted = table.cases("quick").map { case -> case.members.text("emoji").also { case.members.end() } }
        assertEquals(wanted, QuickRules.DEFAULT)
    }

    @Test
    fun thePickersGroups() {
        val wanted = table.cases("picker").map { case ->
            EmojiGroup(case.members.text("title"), case.members.texts("emoji")).also { case.members.end() }
        }
        assertEquals(wanted, PickerEmoji.GROUPS)
    }

    @Test
    fun whichOfTheQuickRowIsGiven() = table.run("given") { case ->
        val row = case.texts("row")
        val keys = case.list("given").map {
            when (it) {
                is Json.Null -> null
                is Json.Text -> it.value
                else -> RuleTable.unknown("given", it)
            }
        }
        if (keys.size != row.size) RuleTable.unknown("number of keys", keys.size)
        row.zip(keys, ::QuickReaction) to QuickRules.row(row, case.reactions())
    }

    @Test
    fun whatATapAsks() = table.run("tap") { case ->
        val given = QuickRules.row(listOf(case.text("emoji")), case.reactions()).single()
        (case.text("asks") to case.bool("on")) to QuickRules.tap(given)
    }

    @Test
    fun theMenusEntries() {
        val held = table.cases("menu").map { case ->
            val item = item(case.name)
            case.members.run {
                val action = textOrNull("action")?.let(::action)
                assertEquals(case.name, text("key"), item.key)
                assertEquals(case.name, long("group"), item.group.toLong())
                // The app's own stand there for a text, without an action of the facade.
                val alone = action?.let { MenuRules.entries(listOf(it), hasText = false) }
                assertEquals(case.name, if (item in MenuRules.TEXT) null else listOf(item), alone)
                end()
            }
            item
        }
        assertEquals("every entry", MenuItem.entries.toSet(), held.toSet())
    }

    @Test
    fun theMenusOrder() {
        val seen = HashSet<MessageAction>()
        table.run("entries") { case ->
            val listed = case.texts("actions").map(::action)
            seen += listed
            (case.bool("quick") to case.texts("entries").map(::item)) to
                (MenuRules.quick(listed) to MenuRules.entries(listed, case.bool("text")))
        }
        assertEquals("every action", MessageAction.entries.toSet(), seen)
    }
}
