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
}
