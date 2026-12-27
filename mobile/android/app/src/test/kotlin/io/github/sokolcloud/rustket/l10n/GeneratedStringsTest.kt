package io.github.sokolcloud.rustket.l10n

import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.app.ListRules
import io.github.sokolcloud.rustket.app.MediaKind
import io.github.sokolcloud.rustket.app.OpenMedia
import io.github.sokolcloud.rustket.app.OpenRoom
import io.github.sokolcloud.rustket.app.SavedLine
import io.github.sokolcloud.rustket.app.StatusText
import io.github.sokolcloud.rustket.app.ViewerPlace
import io.github.sokolcloud.rustket.ffi.Abilities
import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.AccountSnapshot
import io.github.sokolcloud.rustket.ffi.Connection
import io.github.sokolcloud.rustket.ffi.Encryption
import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.PushState
import io.github.sokolcloud.rustket.ffi.PushStatus
import io.github.sokolcloud.rustket.ffi.SavedData
import io.github.sokolcloud.rustket.ffi.SyncStatus
import io.github.sokolcloud.rustket.ffi.TextArg
import io.github.sokolcloud.rustket.ffi.TextValue
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.w3c.dom.Element
import java.io.File
import java.util.Locale
import javax.xml.parsers.DocumentBuilderFactory

/**
 * The generated table and resource files together, without Android: the resources are read
 * from `src/main/res` with aapt2's text rules (escapes, trimmed and collapsed raw white space),
 * the ids come from `R`.
 */
class GeneratedStringsTest {
    private fun resDir(): File = listOf(File("src/main/res"), File("app/src/main/res"))
        .firstOrNull { File(it, "values/l10n.xml").isFile }
        ?: error("src/main/res/values/l10n.xml not found from ${File(".").absolutePath}")

    /** The repository root: the module directory is `mobile/android/app`. */
    private fun repo(): File = listOf(File("../../.."), File("../.."), File("."))
        .firstOrNull { File(it, "crates/rustket/locales").isDirectory }
        ?: error("crates/rustket/locales not found from ${File(".").absolutePath}")

    private val languages = listOf(
        "en" to "values", "ru" to "values-ru", "es" to "values-es", "th" to "values-th", "zh" to "values-zh",
    )

    /**
     * The desktop's and the mobile-only locale files: key -> language -> text, read line by line
     * as the desktop's `i18n.rs` reads them (a key line, then `  <lang>: "<JSON string>"`).
     */
    private fun locales(): Map<String, Map<String, String>> {
        val out = mutableMapOf<String, MutableMap<String, String>>()
        val dirs = listOf(File(repo(), "crates/rustket/locales"), File(repo(), "mobile/locales"))
        for (file in dirs.flatMap { it.listFiles()!!.toList() }.filter { it.name.endsWith(".yml") }) {
            var key = ""
            for (line in file.readLines()) {
                if (line.isBlank() || line.startsWith("_version")) continue
                if (!line.startsWith(" ")) {
                    key = line.trimEnd(':')
                    continue
                }
                val (lang, json) = line.trim().split(": ", limit = 2)
                out.getOrPut(key) { mutableMapOf() }[lang] = unjson(json)
            }
        }
        return out
    }

    /** A JSON string literal's value. */
    private fun unjson(s: String): String {
        val b = StringBuilder()
        var i = 1
        while (i < s.length - 1) {
            val c = s[i]
            if (c != '\\') {
                b.append(c)
                i++
                continue
            }
            when (val e = s[i + 1]) {
                'n' -> b.append('\n')
                't' -> b.append('\t')
                'r' -> b.append('\r')
                'b' -> b.append('\b')
                'f' -> b.append('\u000c')
                'u' -> b.append(s.substring(i + 2, i + 6).toInt(16).toChar()).also { i += 4 }
                else -> b.append(e)
            }
            i += 2
        }
        return b.toString()
    }

    /** aapt2's reading of a resource text (after XML entities). */
    private fun aapt(raw: String): String {
        // (character, escaped)
        val chars = mutableListOf<Pair<Char, Boolean>>()
        var i = 0
        while (i < raw.length) {
            if (raw[i] == '\\') {
                val c = when (val e = raw[i + 1]) {
                    'n' -> '\n'
                    't' -> '\t'
                    'u' -> raw.substring(i + 2, i + 6).toInt(16).toChar().also { i += 4 }
                    else -> e
                }
                chars += c to true
                i += 2
            } else {
                chars += raw[i] to false
                i++
            }
        }
        val rawSpace = { p: Pair<Char, Boolean> -> !p.second && p.first.isWhitespace() }
        while (chars.isNotEmpty() && rawSpace(chars.first())) chars.removeAt(0)
        while (chars.isNotEmpty() && rawSpace(chars.last())) chars.removeAt(chars.size - 1)
        val out = StringBuilder()
        var previousRawSpace = false
        for (p in chars) {
            if (rawSpace(p)) {
                if (!previousRawSpace) out.append(' ')
                previousRawSpace = true
            } else {
                out.append(p.first)
                previousRawSpace = false
            }
        }
        return out.toString()
    }

    private fun ids(kind: Class<*>): Map<Int, String> =
        kind.fields.associate { it.getInt(null) to it.name }

    /** A [StringSource] over one language's generated file. */
    private inner class FileSource(dir: String, val locale: Locale, val category: (Int) -> String) :
        StringSource {
        val strings = mutableMapOf<String, String>()
        val plurals = mutableMapOf<String, Map<String, String>>()
        private val stringIds = ids(R.string::class.java)
        private val pluralIds = ids(R.plurals::class.java)

        init {
            val doc = DocumentBuilderFactory.newInstance().newDocumentBuilder()
                .parse(File(resDir(), "$dir/l10n.xml"))
            val root = doc.documentElement
            val nodes = root.childNodes
            for (i in 0 until nodes.length) {
                val el = nodes.item(i) as? Element ?: continue
                val name = el.getAttribute("name")
                when (el.tagName) {
                    "string" -> strings[name] = aapt(el.textContent)
                    "plurals" -> {
                        val items = el.getElementsByTagName("item")
                        plurals[name] = (0 until items.length).associate {
                            val item = items.item(it) as Element
                            item.getAttribute("quantity") to aapt(item.textContent)
                        }
                    }
                }
            }
        }

        override fun string(res: Int, args: Array<Any>): String =
            String.format(locale, strings.getValue(stringIds.getValue(res)), *args)

        override fun plural(res: Int, quantity: Int, args: Array<Any>): String {
            val items = plurals.getValue(pluralIds.getValue(res))
            return String.format(locale, items[category(quantity)] ?: items.getValue("other"), *args)
        }
    }

    private fun ru(q: Int): String {
        val n = Math.abs(q.toLong())
        return when {
            n % 10 == 1L && n % 100 != 11L -> "one"
            n % 10 in 2L..4L && n % 100 !in 12L..14L -> "few"
            else -> "many"
        }
    }

    private fun text(name: String, value: String) = TextArg(name, TextValue.Text(value))
    private fun nested(name: String, key: String, vararg args: TextArg) =
        TextArg(name, TextValue.Localized(LocalizedText(key, args.toList())))

    /** Android cuts a long title at its end: the room's name may go, the word for a thread not. */
    @Test
    fun aThreadsTitleEndsWithItsRoom() {
        val entry = L10nTable.entry("mobile.push.thread_title")!!
        for ((lang, dir) in languages) {
            val title = FileSource(dir, Locale.ROOT) { "other" }.string(entry.res, arrayOf("general"))
            assertTrue("$lang: $title", title.endsWith(" · general") && title.length > " · general".length)
        }
    }

    @Test
    fun thePlaceOfAPictureIsItsNumberOfAll() {
        val place = ViewerPlace(OpenMedia(OpenRoom("s", "R"), null, MediaKind.PICTURE, "u", null), place = 2 to 4)
        val said = languages.associate { (lang, dir) -> lang to TextResolver(FileSource(dir, Locale.ROOT) { "other" }).resolve(place.where!!) }
        assertEquals(mapOf("en" to "2 of 4", "ru" to "2 из 4", "es" to "2 de 4", "th" to "2 จาก 4", "zh" to "第 2 张，共 4 张"), said)
    }

    @Test
    fun everyTableEntryHasItsResourceInEveryLanguage() {
        val sources = languages.map { (_, dir) -> FileSource(dir, Locale.ROOT) { "other" } }
        val stringIds = ids(R.string::class.java)
        val pluralIds = ids(R.plurals::class.java)
        assertTrue("${L10nTable.keys.size}", L10nTable.keys.size > 100)
        for (key in L10nTable.keys) {
            val entry = L10nTable.entry(key)
            assertNotNull(key, entry)
            entry!!
            val name = (if (entry.plural) pluralIds else stringIds)[entry.res]
            assertEquals(key.replace('.', '_').replace('-', '_'), name)
            for (s in sources) {
                assertTrue("$key in ${s.locale}", if (entry.plural) name in s.plurals else name in s.strings)
            }
        }
    }

    @Test
    fun aRoomPreviewReadsAsOnTheDesktop() {
        val en = TextResolver(FileSource("values", Locale.ENGLISH) { if (it == 1) "one" else "other" })
        val ru = TextResolver(FileSource("values-ru", Locale.forLanguageTag("ru"), ::ru))
        val zh = TextResolver(FileSource("values-zh", Locale.forLanguageTag("zh")) { "other" })
        val file = LocalizedText(
            "preview.you",
            listOf(nested("text", "mobile.preview.named", nested("label", "preview.file"), text("name", "50% 'a' & <b>.pdf"))),
        )
        assertEquals("You: File: 50% 'a' & <b>.pdf", en.resolve(file))
        assertEquals("Вы: Файл: 50% 'a' & <b>.pdf", ru.resolve(file))
        assertEquals("你：文件: 50% 'a' & <b>.pdf", zh.resolve(file))
        val others = { n: Long ->
            LocalizedText("typing.and_others", listOf(text("first", "alice"), TextArg("count", TextValue.Count(n))))
        }
        assertEquals("alice and 1 other", en.resolve(others(1)))
        assertEquals("alice and 2 others", en.resolve(others(2)))
        for (n in listOf(0L, 1, 2, 5, 11, 21, 22, 25, 101, 111)) {
            assertEquals("$n", "alice и ещё $n", ru.resolve(others(n)))
        }
    }

    /** The offline cache's strip (docs/mobile.md, "Offline cache") reads in Russian. */
    @Test
    fun theSavedLineReadsInRussian() {
        val ru = TextResolver(FileSource("values-ru", Locale.forLanguageTag("ru"), ::ru))
        fun account(connection: Connection) = AccountSnapshot(
            1u, "s1", AccountPhase.SignedIn, connection,
            SyncStatus.Idle, null, null,
            Abilities(false, false, false, false, false),
            SavedData(1L), Encryption.Off,
            push = PushState(PushStatus.NO_TOKEN, null),
        )
        val offline = ListRules.strip(account(Connection.Offline), 0, SavedLine("14:05"))
        assertEquals(listOf("Нет соединения", "Показаны данные от 14:05"), offline.map { ru.resolve(it.text) })
        val connecting = ListRules.strip(account(Connection.Connecting), 0, SavedLine(null))
        assertEquals(listOf("Показаны сохранённые данные, идёт подключение…"), connecting.map { ru.resolve(it.text) })
    }

    /** The room the strip keeps for a lost connection's detail is that of its longest text, whatever stands there. */
    @Test
    fun aLostConnectionsDetailHasTheRoomOfItsLongestText() {
        fun line(retryInMs: ULong?) = StatusText.connection(AccountPhase.SignedIn, Connection.Reconnecting(3u, retryInMs, null), 0)
        for ((lang, dir) in languages) {
            val texts = TextResolver(FileSource(dir, Locale.forLanguageTag(lang)) { if (lang == "ru") ru(it) else if (it == 1 && lang in listOf("en", "es")) "one" else "other" })
            val room = texts.resolve(line(null).detailRoom!!)
            // The longest pause of the core is 60 s.
            for (seconds in 0uL..60uL) {
                val now = line(seconds * 1_000u)
                assertEquals(room, texts.resolve(now.detailRoom!!))
                val detail = texts.resolve(now.detail!!)
                assertTrue("$lang: $detail", detail.length <= room.length)
            }
        }
        // Nothing else holds a room: a failure has no detail, a sync's goes when it is due.
        val error = ErrorInfo(ErrorKind.Timeout, null)
        assertNull(StatusText.connection(AccountPhase.SignedIn, Connection.Failed(error), 0).detailRoom)
        assertNull(StatusText.sync(SyncStatus.Retrying(1u, 4_000u, error), Connection.Online, 0)!!.detailRoom)
    }

    /** The room the strip keeps for a lost connection's sentence is that of the one with its reason, which joins it at the second attempt. */
    @Test
    fun aLostConnectionsSentenceHasTheRoomOfItsReason() {
        val reasons = listOf(
            ErrorInfo(ErrorKind.Network, null), ErrorInfo(ErrorKind.Timeout, null), ErrorInfo(ErrorKind.RateLimited(null), null),
            ErrorInfo(ErrorKind.Server, null), ErrorInfo(ErrorKind.Server, "HTTP 502"), ErrorInfo(ErrorKind.Internal, "x"),
        )
        for ((lang, dir) in languages) {
            val texts = TextResolver(FileSource(dir, Locale.forLanguageTag(lang)) { "other" })
            for (why in reasons) for (retryInMs in listOf(null, 1_000uL)) {
                fun line(attempt: UInt) = StatusText.connection(AccountPhase.SignedIn, Connection.Reconnecting(attempt, retryInMs, why), 0)
                val room = texts.resolve(line(1u).textRoom!!)
                assertEquals(texts.resolve(line(2u).text), room)
                val now = texts.resolve(line(1u).text)
                assertTrue("$lang: $now", now.length <= room.length)
                // From then on the sentence says it.
                assertNull(line(2u).textRoom)
            }
            // Nothing will join it.
            assertNull(StatusText.connection(AccountPhase.SignedIn, Connection.Reconnecting(1u, null, null), 0).textRoom)
        }
    }

    /** Each file names its own language, which the app's resolver formats and selects plurals in. */
    @Test
    fun eachFileNamesItsLanguage() {
        for ((lang, dir) in languages) {
            assertEquals(dir, lang, FileSource(dir, Locale.ROOT) { "other" }.strings["l10n_language"])
        }
    }

    /** The desktop's plural variant (`i18n.rs`, `PluralRule`) for [n] in [lang]. */
    private fun desktopVariant(lang: String, n: Long): String = when (lang) {
        "en", "es" -> if (n == 1L) "one" else "many"
        "ru" -> {
            val (m10, m100) = n % 10 to n % 100
            when {
                m10 == 1L && m100 != 11L -> "one"
                m10 in 2L..4L && m100 !in 12L..14L -> "few"
                else -> "many"
            }
        }
        else -> "many"
    }

    /**
     * Every exported key, in every language, resolved through the generated files with argument
     * values that contain format sequences and in the reverse of the table's order, reads exactly
     * as the desktop's text with the same values substituted by name, and logs nothing.
     */
    @Test
    fun everyExportedTextReadsAsTheDesktopsInEveryLanguage() {
        val texts = locales()
        val category = mapOf<String, (Int) -> String>(
            "en" to { q -> if (q == 1) "one" else "other" },
            "ru" to ::ru,
            "es" to { q -> if (q == 1) "one" else if (q != 0 && q % 1_000_000 == 0) "many" else "other" },
            "th" to { _ -> "other" },
            "zh" to { _ -> "other" },
        )
        var checked = 0
        for ((lang, dir) in languages) {
            val logs = mutableListOf<String>()
            val source = FileSource(dir, Locale.forLanguageTag(lang), category.getValue(lang))
            val resolver = TextResolver(source, debugLog = { logs += it })
            for (key in L10nTable.keys.sorted()) {
                val entry = L10nTable.entry(key)!!
                val counts = if (entry.plural) listOf(0L, 1, 2, 5, 11, 21, 22, 25, 101, 111, 1_000_000) else listOf(0L)
                for (n in counts) {
                    val values = entry.args.associateWith { name ->
                        if (entry.plural && name == "count") "$n" else "<$name 100% %s %1\$s %%>"
                    }
                    val args = entry.args.map { name ->
                        if (entry.plural && name == "count") TextArg(name, TextValue.Count(n))
                        else text(name, values.getValue(name))
                    }.reversed()
                    val desktopKey = if (entry.plural) "${key}_${desktopVariant(lang, n)}" else key
                    var expected = texts.getValue(desktopKey).getValue(lang)
                    for ((name, value) in values) expected = expected.replace("%{$name}", value)
                    assertEquals("$lang $key $n", expected, resolver.resolve(LocalizedText(key, args)))
                    checked++
                }
            }
            assertEquals(lang, emptyList<String>(), logs)
        }
        assertTrue("$checked", checked > 500)
    }
}
