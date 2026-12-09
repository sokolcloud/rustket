package io.github.sokolcloud.rustket.app

import org.junit.Assert.assertEquals
import org.junit.Test

class BuildLineTest {
    @Test
    fun aRevisionAddsItsFirstSevenDigits() {
        assertEquals(
            "Rustket 0.5.0+1 (fa70164)",
            BuildLine.text("0.5.0+1", "fa70164229d82dfaece249f63af0b3c830d2810b"),
        )
    }

    @Test
    fun noRevisionIsTheVersionAlone() {
        assertEquals("Rustket 0.5.0+1", BuildLine.text("0.5.0+1", ""))
    }

    @Test
    fun aMalformedRevisionCountsAsNone() {
        for (bad in listOf(
            "fa70164",
            "FA70164229D82DFAECE249F63AF0B3C830D2810B",
            "fa70164229d82dfaece249f63af0b3c830d2810b0",
            "xyz",
            "unknown",
            " fa70164229d82dfaece249f63af0b3c830d2810",
        )) {
            assertEquals(bad, "Rustket 0.5.0", BuildLine.text("0.5.0", bad))
        }
    }
}
