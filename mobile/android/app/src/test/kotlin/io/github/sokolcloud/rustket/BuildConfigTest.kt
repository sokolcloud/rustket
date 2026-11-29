package io.github.sokolcloud.rustket

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class BuildConfigTest {
    @Test
    fun versionNameComesFromCargoWorkspace() {
        assertTrue(
            "VERSION_NAME '${BuildConfig.VERSION_NAME}' is not x.y.z",
            Regex("""\d+\.\d+\.\d+""").matches(BuildConfig.VERSION_NAME),
        )
    }

    @Test
    fun applicationIdIsFixed() {
        assertEquals("io.github.sokolcloud.rustket", BuildConfig.APPLICATION_ID)
    }
}
