package io.github.sokolcloud.rustket.app

import java.lang.reflect.Modifier
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * No file-level static of the room's UI files may hold a map, a collection or a Compose state:
 * such a static kept every opened room, its snapshots and its activity alive.
 */
class NoStaticRoomStateTest {
    @Test
    fun theRoomFilesKeepNothingStatic() {
        val loader = javaClass.classLoader
        val offenders = listOf(
            "io.github.sokolcloud.rustket.ui.RoomScreenKt",
            "io.github.sokolcloud.rustket.ui.MessageRowKt",
            "io.github.sokolcloud.rustket.ui.SelectTextScreenKt",
            "io.github.sokolcloud.rustket.ui.PickRoomKt",
            // The third-party notices live only while their screen is shown.
            "io.github.sokolcloud.rustket.ui.NoticesScreenKt",
        ).flatMap { name ->
            Class.forName(name, false, loader).declaredFields
                .filter { Modifier.isStatic(it.modifiers) }
                .filter {
                    val t = it.type
                    Map::class.java.isAssignableFrom(t) || Collection::class.java.isAssignableFrom(t) ||
                        t.name.startsWith("androidx.compose.foundation.lazy") || t.name.startsWith("androidx.compose.runtime")
                }
                .map { "$name.${it.name}: ${it.type.name}" }
        }
        assertTrue(offenders.toString(), offenders.isEmpty())
    }

    /**
     * `NoticesScreenKt`, `NoticeBlocks` and the file class of Notices.kt keep no static at all but
     * their constants (no cache of the text).
     */
    @Test
    fun theNoticesKeepNoStaticButTheirConstants() {
        val loader = javaClass.classLoader
        val allowed = setOf("INSTANCE", "ASSET", "MAX_BLOCK", "\$stable")
        val classes = listOf(
            "io.github.sokolcloud.rustket.ui.NoticesScreenKt",
            "io.github.sokolcloud.rustket.app.NoticeBlocks",
        ).map { Class.forName(it, false, loader) } +
            // Notices.kt has no file-level property or function today, so no class of its own.
            listOfNotNull(
                try {
                    Class.forName("io.github.sokolcloud.rustket.app.NoticesKt", false, loader)
                } catch (_: ClassNotFoundException) {
                    null
                },
            )
        val offenders = classes.flatMap { c ->
            c.declaredFields
                .filter { Modifier.isStatic(it.modifiers) && !it.isSynthetic && it.name !in allowed }
                .map { "${c.name}.${it.name}: ${it.type.name}" }
        }
        assertTrue(offenders.toString(), offenders.isEmpty())
    }
}
