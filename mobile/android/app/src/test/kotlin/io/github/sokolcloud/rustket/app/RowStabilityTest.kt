package io.github.sokolcloud.rustket.app

import java.lang.reflect.Method
import java.lang.reflect.Modifier
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * A row of the timeline that did not change is not composed again (somebody types, a message comes):
 * what the row's functions are handed is compared by its content or stays the same object, and no
 * callback of a row is made anew with each snapshot. Read from the compiled classes and the sources.
 */
class RowStabilityTest {
    private val sources = listOf("src/main/kotlin/io/github/sokolcloud/rustket", "app/src/main/kotlin/io/github/sokolcloud/rustket")
        .map { java.io.File(it) }.first { it.isDirectory }

    /** The patterns of compose-stability.conf, as the compiler reads them: `*` is a part of a name, `**` any. */
    private val named: List<Regex> by lazy {
        java.io.File(sources, "../../../../../../../compose-stability.conf").readLines()
            .map { it.substringBefore("//").trim() }.filter { it.isNotEmpty() }
            .map { p -> Regex(p.split("**").joinToString(".*") { part -> part.split("*").joinToString("[^.]*") { Regex.escape(it) } }) }
    }

    /**
     * Held by the screen for as long as the room is open, or remembered ([RoomFormats]: until its day
     * or language changes; [CallContext]: until the connection or a call does; [FailureVoices]: the
     * app's): the same object at each composition of the list.
     */
    private val held = setOf("app.AppCore", "app.RoomSession", "app.FailureVoices", "ui.RoomFormats", "ui.CallContext")

    /** Made by the row for its own parts, so they are composed when the row is. */
    private val ofTheRow = held + setOf("app.MessageActions", "ui.AttachmentContext", "ui.MediaContext")

    private val kotlinNames = mapOf(
        "java.util.List" to "kotlin.collections.List",
        "java.util.Set" to "kotlin.collections.Set",
        "java.util.Map" to "kotlin.collections.Map",
    )

    /** Whether the compiler compares a value of [type] by its content. */
    private fun stable(type: Class<*>): Boolean {
        if (type.kotlin.javaPrimitiveType != null || type.isEnum || type == String::class.java) return true
        if (kotlin.Function::class.java.isAssignableFrom(type)) return true
        // Compose's own (a modifier, a styled text) are marked in their sources.
        if (type.name.startsWith("androidx.compose.")) return true
        val name = (kotlinNames[type.name] ?: type.name).replace('$', '.')
        if (named.any { it.matches(name) }) return true
        // What the compiler found out about a class of the app, 0: stable.
        val field = type.declaredFields.firstOrNull { it.name == "\$stable" } ?: return false
        return field.getInt(null) == 0
    }

    /** The composables of [file]: those that take a composer. */
    private fun composables(file: String): List<Method> =
        Class.forName("$PACKAGE.ui.$file").declaredMethods.filter { m ->
            Modifier.isStatic(m.modifiers) && "\$lambda" !in m.name && !m.name.startsWith("access$") &&
                m.parameterTypes.any { it.name == COMPOSER }
        }

    private fun Method.simple() = name.substringBefore('-').substringBefore('$')

    /** The parameters that are compared by instance and are not [allowed]. */
    private fun unstable(m: Method, allowed: Set<String>): List<String> = m.parameterTypes
        .filterNot(::stable).map { it.name.removePrefix("$PACKAGE.") }
        .filterNot { it in allowed }.map { "${m.simple()}: $it" }

    @Test
    fun aRowIsHandedOnlyWhatStaysTheSame() {
        val row = composables("MessageRowKt").single { it.simple() == "MessageLine" }
        // Skipped at all: no result, and none of the marks that keep the compiler from it.
        assertEquals(Void.TYPE, row.returnType)
        assertTrue(TimelineItem.Message::class.java in row.parameterTypes)
        assertEquals(emptyList<String>(), unstable(row, held))
        val others = composables("MessageRowKt").filter { it.simple() in setOf("DaySeparator", "UnreadDivider") } +
            composables("RoomScreenKt").filter { it.simple() in setOf("TopLine", "ThreadHeadLine") }
        assertEquals(4, others.size)
        assertEquals(emptyList<String>(), others.flatMap { unstable(it, held) })
    }

    @Test
    fun thePartsOfARowAreHandedOnlyWhatStaysTheSame() {
        val files = listOf("MessageRowKt", "AttachmentsKt", "FileCardsKt")
        val all = files.flatMap(::composables).filter { it.returnType == Void.TYPE }
        // The names a row is made of are among them.
        val parts = setOf("Body", "RichBlocks", "Reactions", "ThreadLine", "Header", "Attachments", "PictureView", "FileCard")
        assertEquals(emptySet<String>(), parts - all.map { it.simple() }.toSet())
        assertEquals(emptyList<String>(), all.flatMap { unstable(it, ofTheRow) })
    }

    /**
     * No mark in the sources, and the compiler's switches in the class files: rows are skipped, also
     * where a parameter is compared by instance.
     */
    @Test
    fun theRowsAreCompiledToBeSkipped() {
        for (file in listOf("MessageRowKt", "AttachmentsKt")) {
            val bytes = Class.forName("$PACKAGE.ui.$file").let { c -> c.getResourceAsStream("$file.class")!!.use { it.readBytes() } }
            val names = String(bytes, Charsets.ISO_8859_1)
            // The marks that keep a function from being skipped leave no trace in the class file.
            val source = java.io.File(sources, "ui/${file.removeSuffix("Kt")}.kt").readText()
            for (mark in listOf("NonSkippableComposable", "NonRestartableComposable")) assertTrue("$file: $mark", mark !in source)
            for (call in listOf("skipToGroupEnd", "changedInstance")) assertTrue("$file: $call", call in names)
        }
    }

    @Test
    fun noCallbackOfARowIsMadeForItsItem() {
        val source = SourceGuard.stripComments(java.io.File(sources, "ui/RoomScreen.kt").readText())
        val lambdas = lambdas(call(source, "MessageLine(")).filterNot { it.startsWith("{ it.id ==") }
        assertTrue("the rows' callbacks", lambdas.isNotEmpty())
        assertEquals(emptyList<String>(), lambdas.filter { Regex("""\b(item|index|view|v)\b""").containsMatchIn(it) })
    }

    /** What stands in the parentheses of the one call of [name] in [source]. */
    private fun call(source: String, name: String): String {
        val at = source.indexOf(name) + name.length
        assertEquals("one call of $name", -1, source.indexOf(name, at))
        var depth = 1
        var end = at
        while (depth > 0) when (source[end++]) {
            '(' -> depth++
            ')' -> depth--
        }
        return source.substring(at, end - 1)
    }

    private fun lambdas(args: String): List<String> {
        val out = ArrayList<String>()
        var depth = 0
        var start = 0
        for ((i, c) in args.withIndex()) when (c) {
            '{' -> if (depth++ == 0) start = i
            '}' -> if (--depth == 0) out += args.substring(start, i + 1)
        }
        return out
    }

    /**
     * `List`, `Set` and `Map` stand in compose-stability.conf: a collection that changes in place is
     * its class's own, never handed on under one of these names while it still changes.
     */
    @Test
    fun aCollectionThatChangesInPlaceStaysInItsClass() {
        val changes = """(?:(?:Array|Mutable)(?:List|Deque)|(?:Linked)?Hash(?:Set|Map)|Mutable(?:Set|Map)|mutable(?:List|Set|Map)Of|arrayListOf|hash(?:Set|Map)Of|linked(?:Set|Map)Of|mutableState(?:List|Map)Of|SnapshotState(?:List|Map))"""
        // A property of a class or a file (up to four spaces deep) that holds one.
        val property = Regex("""(?m)^( {0,4})((?:\w+ )*)va[lr] (\w+)[^=\n]*(?:=\s*|:\s*)$changes\b""")
        // A parameter, result or type argument that names one.
        val named = Regex("""(?m)^.*(?:StateFlow<|\)\s*:\s*)(?:ArrayList|Mutable(?:List|Set|Map)|Hash(?:Set|Map))\b.*$""")
        val found = ArrayList<String>()
        sources.walk().filter { it.isFile && it.extension == "kt" }.forEach { f ->
            val text = SourceGuard.stripComments(f.readText())
            property.findAll(text).filter { "private" !in it.groupValues[2] }.mapTo(found) { "${f.name}: ${it.groupValues[3]}" }
            named.findAll(text).mapTo(found) { "${f.name}: ${it.value.trim()}" }
        }
        // The jobs of an account, no screen's.
        assertEquals(listOf("AppCore.kt: jobs"), found)
    }

    private companion object {
        const val PACKAGE = "io.github.sokolcloud.rustket"
        const val COMPOSER = "androidx.compose.runtime.Composer"
    }
}
